# Realtime Media: WebRTC P2P / SFU / Livestream

## Mục lục
1. Vai trò thật sự của backend Java trong media
2. WebRTC căn bản: signaling, ICE, STUN, TURN
3. Chọn topology: P2P, SFU, MCU
4. Cuộc gọi 1-1 (P2P): state machine & signaling
5. TURN credential ngắn hạn
6. Gọi nhóm với SFU
7. Kiến trúc livestream
8. Backend cho livestream: stream key, webhook, trạng thái, người xem, live chat
9. Build hay dùng dịch vụ
10. Checklist

---

## 1. Vai trò của backend Java

**Backend Java không xử lý luồng audio/video.** Encode, decode, chuyển mã, định tuyến gói RTP là việc của trình duyệt/app, SFU (LiveKit, mediasoup, Janus, Jitsi), media server (SRS, MediaMTX, OvenMediaEngine, FFmpeg) và CDN. Cố truyền video qua Spring Boot là sai kiến trúc.

Backend Java đảm nhận **control plane**:
- Xác thực, phân quyền: ai được gọi ai, ai được phát, ai được xem.
- **Signaling**: trao đổi SDP offer/answer và ICE candidate (qua WebSocket sẵn có).
- Trạng thái nghiệp vụ: cuộc gọi (đổ chuông, nhận, kết thúc, nhỡ), phòng, buổi live.
- Cấp **credential ngắn hạn** cho TURN, SFU, URL phát/xem.
- Nhận **webhook** từ media server/SFU (bắt đầu phát, rời phòng, ghi hình xong).
- Số người xem, live chat, quà tặng, lịch sử, thông báo, thanh toán, kiểm duyệt.

## 2. WebRTC căn bản

- **SDP**: mô tả codec và luồng media. Bên gọi tạo **offer**, bên nhận trả **answer**.
- **ICE candidate**: các địa chỉ mạng mỗi bên có thể nhận media. Candidate được trao đổi dần (trickle ICE).
- **STUN**: giúp client biết IP/port công khai của mình. Rẻ, không chuyển tiếp media.
- **TURN**: **chuyển tiếp media** khi hai bên không kết nối trực tiếp được (NAT đối xứng, firewall doanh nghiệp, một số mạng di động). Tốn băng thông vì toàn bộ luồng đi qua server. Một phần đáng kể cuộc gọi thực tế phải đi qua TURN, nên **không có TURN thì sản phẩm gọi video sẽ hỏng với một nhóm người dùng**.
- Server signaling **không cần hiểu nội dung SDP**, chỉ cần chuyển đúng người, đúng trạng thái, có giới hạn kích thước.

## 3. Chọn topology

| Topology | Mô tả | Quy mô | Chi phí server | Ghi chú |
|---|---|---|---|---|
| **P2P / mesh** | Mỗi cặp nối trực tiếp | 1-1; tối đa 3–4 người | Chỉ signaling + TURN | Upload tăng theo số người; pin/CPU điện thoại chịu không nổi khi đông |
| **SFU** | Mỗi người gửi 1 luồng lên server, server chuyển tiếp cho người khác (không giải mã) | Nhóm vài chục người tương tác; hàng trăm/nghìn người xem với simulcast | Băng thông server | **Mặc định cho gọi nhóm**, hỗ trợ ghi hình (egress) |
| MCU | Server trộn thành một luồng | Thiết bị yếu, tích hợp SIP | CPU rất cao | Ít dùng cho sản phẩm mới |

Quy tắc: **1-1 dùng P2P + TURN**, **từ 3 người trở lên dùng SFU**. Không tự viết SFU.

## 4. Cuộc gọi 1-1: state machine & signaling

**Trạng thái**

```
           ┌──────── timeout 45s ────────▶ MISSED
INITIATED ─▶ RINGING ─┬─ callee accept ─▶ ACCEPTED ─▶ CONNECTED ─▶ ENDED
                      ├─ callee reject ─▶ REJECTED
                      └─ caller cancel ─▶ CANCELLED
```

- Lưu cuộc gọi trong DB (lịch sử, cuộc gọi nhỡ). Trạng thái "đang đổ chuông" có thể giữ thêm trong Redis có TTL để kiểm tra nhanh.
- **Bận**: callee đang trong cuộc gọi khác thì trả `BUSY` ngay.
- **Nhiều thiết bị**: đổ chuông tất cả; **thiết bị nhận đầu tiên thắng** bằng update nguyên tử, sau đó báo các thiết bị khác ngừng đổ chuông.
- **Timeout đổ chuông**: job quét định kỳ (có ShedLock) các cuộc gọi `RINGING` quá hạn, chuyển sang `MISSED` và gửi push "cuộc gọi nhỡ".
- Callee offline: gửi push notification có ưu tiên cao (VoIP push trên iOS) để đánh thức app.

```java
// CallRepository — nhận cuộc gọi nguyên tử: chỉ một thiết bị thắng
@Modifying
@Query("""
        UPDATE Call c SET c.status = com.example.backendservice.entity.enums.CallStatus.ACCEPTED,
                          c.acceptedDeviceId = :deviceId, c.acceptedAt = CURRENT_TIMESTAMP
        WHERE c.id = :callId AND c.calleeId = :calleeId
          AND c.status = com.example.backendservice.entity.enums.CallStatus.RINGING
        """)
int acceptIfRinging(@Param("callId") Long callId, @Param("calleeId") Long calleeId, @Param("deviceId") String deviceId);
```

**Signaling qua STOMP sẵn có**

```java
package com.example.backendservice.model.requests;

import jakarta.validation.constraints.NotNull;
import jakarta.validation.constraints.Size;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

@Getter
@Setter
@NoArgsConstructor
public class CallSignalRequest {

    public enum SignalType { OFFER, ANSWER, ICE_CANDIDATE, RENEGOTIATE }

    @NotNull(message = "Loại tín hiệu không được để trống")
    private SignalType type;

    /** SDP hoặc ICE candidate dạng JSON; server không phân tích, chỉ giới hạn kích thước. */
    @NotNull(message = "Dữ liệu tín hiệu không được để trống")
    @Size(max = 16_000, message = "Dữ liệu tín hiệu quá lớn")
    private String data;
}
```

```java
package com.example.backendservice.websocket.handler;

import com.example.backendservice.model.requests.CallSignalRequest;
import com.example.backendservice.service.CallService;
import jakarta.validation.Valid;
import lombok.RequiredArgsConstructor;
import org.springframework.messaging.handler.annotation.DestinationVariable;
import org.springframework.messaging.handler.annotation.MessageMapping;
import org.springframework.messaging.handler.annotation.Payload;
import org.springframework.stereotype.Controller;

import java.security.Principal;

@Controller
@RequiredArgsConstructor
public class CallSignalingHandler {

    private final CallService callService;

    /** Client gửi /app/calls.{callId}.signal; bên kia nhận ở /user/queue/call-signals. */
    @MessageMapping("calls.{callId}.signal")
    public void signal(@DestinationVariable Long callId,
                       @Valid @Payload CallSignalRequest request,
                       Principal principal) {
        callService.relaySignal(Long.valueOf(principal.getName()), callId, request);
    }
}
```

```java
// CallServiceImpl
@Override
public void relaySignal(Long senderId, Long callId, CallSignalRequest request) {
    CallParticipants participants = callStateStore.getActiveParticipants(callId)   // Redis, không query DB mỗi candidate
            .orElseThrow(() -> new ResourceNotFoundException("Cuộc gọi", "id", callId));

    if (!participants.contains(senderId)) {
        throw new ForbiddenException("Bạn không thuộc cuộc gọi này");
    }
    if (request.getType() == CallSignalRequest.SignalType.OFFER && !participants.isCaller(senderId)) {
        throw new BusinessException("Chỉ bên gọi được gửi offer ban đầu");
    }

    Long peerId = participants.peerOf(senderId);
    realtimeNotifier.toUser(peerId, "call-signals", callConverter.toSignalResponse(callId, senderId, request));
}
```

- Không lưu SDP/candidate vào DB: chúng tạm thời, nhiều, và chứa IP người dùng.
- Signal gửi tới `/user/queue/...` của **đúng người trong cuộc gọi**. Không dùng topic chung, vì ai subscribe cũng sẽ đọc được IP của người khác.
- Rate limit số signal mỗi cuộc gọi để chặn lạm dụng làm kênh chuyển dữ liệu tuỳ ý.

## 5. TURN credential ngắn hạn

Không nhúng username/password TURN cố định vào app, vì chúng sẽ bị trích xuất và dùng làm proxy băng thông miễn phí. coturn hỗ trợ cơ chế **shared secret** (`use-auth-secret` + `static-auth-secret`):
- `username = <unix-timestamp-hết-hạn>:<userId>`
- `credential = Base64(HMAC-SHA1(secret, username))`

Server TURN tự kiểm tra lại mà không cần gọi backend.

```java
package com.example.backendservice.client;

import com.example.backendservice.model.dto.IceServerDto;

import java.util.List;

public interface IceServerProvider {
    List<IceServerDto> issueFor(Long userId);
}
```

```java
package com.example.backendservice.client;

import com.example.backendservice.model.dto.IceServerDto;
import org.springframework.beans.factory.annotation.Value;
import org.springframework.stereotype.Component;

import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.time.Duration;
import java.time.Instant;
import java.util.Base64;
import java.util.List;

@Component
public class CoturnIceServerProvider implements IceServerProvider {

    private static final Duration TTL = Duration.ofHours(1);

    private final byte[] secret;
    private final List<String> stunUrls;
    private final List<String> turnUrls;

    public CoturnIceServerProvider(@Value("${app.rtc.turn.secret}") String secret,
                                   @Value("${app.rtc.stun.urls}") List<String> stunUrls,
                                   @Value("${app.rtc.turn.urls}") List<String> turnUrls) {
        this.secret = secret.getBytes(StandardCharsets.UTF_8);
        this.stunUrls = stunUrls;
        this.turnUrls = turnUrls;   // gồm cả turns:...:443?transport=tcp để vượt firewall chỉ mở 443
    }

    @Override
    public List<IceServerDto> issueFor(Long userId) {
        long expiresAt = Instant.now().plus(TTL).getEpochSecond();
        String username = expiresAt + ":" + userId;
        String credential = hmacSha1Base64(username);
        return List.of(
                new IceServerDto(stunUrls, null, null),
                new IceServerDto(turnUrls, username, credential));
    }

    private String hmacSha1Base64(String value) {
        try {
            Mac mac = Mac.getInstance("HmacSHA1");
            mac.init(new SecretKeySpec(secret, "HmacSHA1"));
            return Base64.getEncoder().encodeToString(mac.doFinal(value.getBytes(StandardCharsets.UTF_8)));
        } catch (GeneralSecurityException ex) {
            throw new IllegalStateException("Không tạo được TURN credential", ex);
        }
    }
}
```

```java
package com.example.backendservice.model.dto;

import lombok.AllArgsConstructor;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

import java.util.List;

@Getter
@Setter
@NoArgsConstructor
@AllArgsConstructor
public class IceServerDto {
    private List<String> urls;
    private String username;
    private String credential;
}
```

Endpoint `GET /api/v1/rtc/ice-servers` (yêu cầu đăng nhập) → `RtcService.getIceServers(userId)` → converter sang `IceServersResponse`. Client lấy ngay trước khi bắt đầu cuộc gọi.

Vận hành TURN: đặt gần người dùng (theo vùng), mở UDP 3478 + dải port relay, TLS 443/TCP. Theo dõi băng thông vì đây là chi phí lớn nhất của gọi P2P. Chặn relay tới dải IP nội bộ (`denied-peer-ip`) để TURN không thành lỗ hổng SSRF vào mạng nội bộ.

## 6. Gọi nhóm với SFU

Ví dụ với **LiveKit** (mã nguồn mở, tự host hoặc cloud). mediasoup/Janus tương tự về vai trò backend.

**Luồng**:
1. Client gọi `POST /api/v1/rooms/{roomId}/join`.
2. Service kiểm tra quyền (thành viên, bị ban chưa, phòng còn mở không, vai trò host/speaker/viewer).
3. Service yêu cầu `SfuTokenIssuer` (outbound, `client/`) cấp **access token ngắn hạn** với quyền đúng vai trò (publish/subscribe/data).
4. Client dùng token kết nối thẳng tới SFU. **Media không đi qua backend Java.**
5. SFU gửi **webhook** (participant joined/left, room finished, egress ended) → controller nội bộ → service cập nhật trạng thái, thời lượng, tính phí.

```java
package com.example.backendservice.client;

import java.time.Duration;

public interface SfuTokenIssuer {

    record Grant(String roomName, String identity, String displayName,
                 boolean canPublish, boolean canSubscribe, boolean canPublishData, Duration ttl) {
    }

    String issue(Grant grant);
}
```

Implementation nên dùng SDK server chính thức của SFU (LiveKit có SDK cho JVM). Nếu tự ký JWT (thư viện nimbus-jose-jwt đã có sẵn khi dùng Spring Security OAuth2), token LiveKit gồm: `iss` = API key, `sub` = identity, `exp`/`nbf`, và claim `video` chứa `room`, `roomJoin`, `canPublish`, `canSubscribe`, `canPublishData`; ký HS256 bằng API secret. **Đối chiếu tài liệu phiên bản SFU đang dùng** trước khi triển khai.

Webhook từ SFU:
- **Luôn xác minh chữ ký** theo tài liệu nhà cung cấp (LiveKit gửi JWT trong header `Authorization` kèm hash của body). Không có chữ ký hợp lệ thì trả 401.
- Xử lý **idempotent** theo id event (webhook được gửi lại khi timeout).
- Trả 2xx nhanh; việc nặng đẩy sang xử lý bất đồng bộ.

Ghi hình: dùng egress của SFU ghi thẳng lên object storage (S3/MinIO). Webhook "egress ended" → service lưu metadata bản ghi → tạo URL xem có ký.

Tối ưu băng thông nhóm: bật **simulcast** (client gửi nhiều độ phân giải) và **dynacast/adaptive stream** (chỉ gửi độ phân giải người xem đang cần). Đây là cấu hình phía client/SFU, nhưng backend nên đặt mặc định đúng trong cấu hình phòng.

## 7. Kiến trúc livestream

```
Người phát (OBS / app)
   │ RTMP / SRT / WHIP (WebRTC ingest)
   ▼
Ingest / Media server (SRS, MediaMTX, OvenMediaEngine ...) ──webhook──▶ Backend Java (xác thực stream key, trạng thái)
   │ chuyển mã ABR (1080p/720p/480p/360p) bằng FFmpeg/GPU
   ▼
Đóng gói HLS / LL-HLS (CMAF) ──▶ Origin / Object storage ──▶ CDN ──▶ Người xem (hls.js, ExoPlayer, AVPlayer)
                                                               ▲
                                   Backend Java: cấp URL xem có ký, đếm người xem, live chat, quà tặng
```

| Giao thức phát tới người xem | Độ trễ điển hình | Quy mô | Dùng khi |
|---|---|---|---|
| HLS / DASH chuẩn | ~6–30s | Rất lớn (CDN) | Sự kiện, thể thao, nội dung không cần tương tác tức thời |
| **LL-HLS / LL-DASH** | ~2–5s | Rất lớn (CDN) | Livestream bán hàng, game, có chat |
| WebRTC (qua SFU) | < 1s | Hàng trăm đến vài nghìn (tốn server) | Đấu giá, cá cược, co-host, tương tác hai chiều |

Mô hình lai phổ biến: khách mời/co-host dùng WebRTC qua SFU; SFU egress thành LL-HLS cho đông đảo người xem qua CDN.

## 8. Backend cho livestream

**Trạng thái buổi live**

```
SCHEDULED ─▶ LIVE ─▶ INTERRUPTED (mất tín hiệu, chờ 60–120s) ─┬─▶ LIVE (phát lại được)
                                                               └─▶ ENDED ─▶ VOD_READY
```

`INTERRUPTED` rất quan trọng: mạng người phát chập chờn thì phiên live không được kết thúc ngay, nếu không người xem sẽ bị đá ra và chat bị đóng.

**Stream key**
- Sinh ngẫu nhiên đủ mạnh (32 byte, `SecureRandom`), **chỉ lưu hash** (SHA-256) giống mật khẩu. Hiển thị cho người phát **một lần**, có nút tạo lại (rotate).
- Stream key không phải stream id công khai. URL xem dùng id khác.

**Webhook xác thực phát** (media server gọi khi có luồng RTMP/SRT tới):
- Endpoint **nội bộ** (`/internal/media/...`): chỉ cho gọi từ mạng nội bộ **và** kiểm tra shared secret/chữ ký trong filter của `security/`.
- Media server chờ phản hồi webhook trước khi nhận luồng, nên phải trả lời nhanh (< 1s): tra hash key có index, không gọi dịch vụ ngoài.
- Quy ước "cho phép/từ chối" khác nhau giữa các media server (nginx-rtmp dựa trên HTTP status 2xx; SRS có quy ước riêng về nội dung phản hồi). Hãy kiểm tra tài liệu phiên bản đang dùng. Controller vẫn giữ quy tắc chung: gọi service, service ném `ForbiddenException` khi key sai.
- Idempotent: `on_publish` gọi lại cho cùng phiên thì không tạo phiên mới.

```java
// LiveStreamServiceImpl
@Override
@Transactional
public void authorizePublish(MediaPublishRequest request) {
    String keyHash = secretHasher.sha256Hex(request.getStreamKey());
    LiveStream stream = liveStreamRepository.findByStreamKeyHash(keyHash)
            .orElseThrow(() -> new ForbiddenException("Stream key không hợp lệ"));

    if (stream.getStatus() == LiveStreamStatus.ENDED) {
        throw new ForbiddenException("Buổi phát đã kết thúc, hãy tạo buổi phát mới");
    }
    if (streamerBanRepository.existsActiveBan(stream.getOwnerId())) {
        throw new ForbiddenException("Tài khoản đang bị hạn chế phát trực tiếp");
    }
    if (stream.getStatus() != LiveStreamStatus.LIVE) {
        stream.markLive(request.getClientIp());   // SCHEDULED/INTERRUPTED -> LIVE
        eventOutbox.append("live_stream", stream.getId().toString(), LiveStreamStartedEvent.TYPE,
                liveStreamConverter.toStartedEvent(stream));   // thông báo follower qua notification service
    }
}
```

Khi `on_unpublish`: chuyển sang `INTERRUPTED` và ghi thời điểm. Job định kỳ (ShedLock) chuyển các phiên `INTERRUPTED` quá thời gian chờ sang `ENDED`, phát event cho xử lý VOD.

**Quyền xem**: stream riêng tư/trả phí cấp **URL/cookie có ký và hết hạn** theo cơ chế của CDN (signed URL/token authentication). Không proxy segment video qua Java.

**Đếm người xem**
- Không đếm theo kết nối WebSocket: nhiều người xem qua CDN mà không mở chat.
- Player gửi heartbeat mỗi 15–30s (`POST /api/v1/streams/{id}/heartbeat`, hoặc qua WebSocket nếu đang mở). Endpoint phải rất nhẹ: không chạm DB, chỉ Redis.

```java
package com.example.backendservice.cache;

public interface ViewerPresenceStore {
    void heartbeat(Long streamId, String viewerKey);
    long countActive(Long streamId);
    long countUnique(Long streamId);
}
```

```java
package com.example.backendservice.cache;

import lombok.RequiredArgsConstructor;
import org.springframework.data.redis.core.StringRedisTemplate;
import org.springframework.stereotype.Component;

import java.time.Duration;

@Component
@RequiredArgsConstructor
public class RedisViewerPresenceStore implements ViewerPresenceStore {

    private static final Duration ACTIVE_WINDOW = Duration.ofSeconds(45);

    private final StringRedisTemplate redis;

    @Override
    public void heartbeat(Long streamId, String viewerKey) {
        long now = System.currentTimeMillis();
        String activeKey = "app:live:viewers:" + streamId;
        redis.opsForZSet().add(activeKey, viewerKey, now);            // score = lần heartbeat cuối
        redis.expire(activeKey, Duration.ofHours(12));
        redis.opsForHyperLogLog().add("app:live:unique:" + streamId, viewerKey);
    }

    @Override
    public long countActive(Long streamId) {
        String activeKey = "app:live:viewers:" + streamId;
        long cutoff = System.currentTimeMillis() - ACTIVE_WINDOW.toMillis();
        redis.opsForZSet().removeRangeByScore(activeKey, 0, cutoff);   // dọn người xem đã rời
        Long size = redis.opsForZSet().zCard(activeKey);
        return size == null ? 0 : size;
    }

    @Override
    public long countUnique(Long streamId) {
        Long size = redis.opsForHyperLogLog().size("app:live:unique:" + streamId);
        return size == null ? 0 : size;
    }
}
```

`viewerKey` = userId nếu đăng nhập, nếu không thì id thiết bị ẩn danh. Job mỗi 5–10 giây đọc `countActive` của các stream đang LIVE rồi broadcast **một** thông điệp số người xem cho mỗi stream, thay vì broadcast mỗi lần có heartbeat. Hàng trăm nghìn người xem một stream thì ZSET quá lớn; khi đó chuyển sang đếm xấp xỉ theo cửa sổ thời gian (HyperLogLog theo từng phút).

**Live chat**
- Tái sử dụng hạ tầng chat (topic theo stream), với khác biệt:
  - **Slow mode** (mỗi người 1 tin / N giây).
  - Rate limit chặt.
  - Bộ lọc từ khoá.
  - Quyền moderator (xoá tin, ban, timeout).
  - Không có read receipt/typing.
- Tải lớn: **gộp tin theo lô** mỗi 200–500ms rồi broadcast một khung, thay vì mỗi tin một khung. Quá đông thì lấy mẫu hiển thị (người xem không đọc kịp hàng nghìn tin/giây).
- Lưu lịch sử chat bất đồng bộ (qua queue) để replay cùng VOD. Không ghi DB đồng bộ cho mỗi tin trong buổi live cực đông.

**Quà tặng/donate**: là **giao dịch tiền**. Dùng idempotency key, ledger (sổ cái) ghi kép, outbox. Hiệu ứng realtime chỉ phát sau khi giao dịch commit. Không tin số tiền từ client.

## 9. Build hay dùng dịch vụ

| Thành phần | Tự vận hành khi | Dùng dịch vụ khi |
|---|---|---|
| TURN | Có đội vận hành, cần kiểm soát chi phí băng thông | Mới bắt đầu (Twilio, Cloudflare Calls/TURN, Xirsys...) |
| SFU | Cần tuỳ biến sâu, dữ liệu phải ở hạ tầng riêng, quy mô lớn làm dịch vụ đắt | Phần lớn sản phẩm: LiveKit Cloud, Agora, Daily, 100ms... |
| Livestream (ingest + transcode + CDN) | Quy mô rất lớn, chi phí dịch vụ vượt chi phí tự làm | Hầu hết trường hợp: Cloudflare Stream, Mux, AWS IVS, BytePlus... |

Senior cần nói rõ với sản phẩm: tự làm media chất lượng cao cần kỹ sư chuyên về media và vận hành 24/7. Backend Java vẫn giữ nguyên vai trò control plane dù chọn phương án nào, nên hãy **đặt SFU/TURN/stream provider sau interface trong `client/`** để đổi nhà cung cấp không ảnh hưởng service.

## 10. Checklist

- [ ] Backend chỉ làm control plane; media đi qua SFU/media server/CDN.
- [ ] 1-1 dùng P2P + TURN; nhóm từ 3 người dùng SFU.
- [ ] State machine cuộc gọi rõ ràng; nhận cuộc gọi nguyên tử; timeout đổ chuông bằng job có ShedLock.
- [ ] Signal chỉ gửi tới queue riêng của người trong cuộc gọi; có giới hạn kích thước và tần suất; không lưu SDP.
- [ ] TURN credential ngắn hạn (HMAC); TURN chặn relay vào mạng nội bộ.
- [ ] Token SFU ngắn hạn, quyền theo vai trò; webhook xác minh chữ ký + idempotent.
- [ ] Livestream: stream key lưu hash, rotate được; webhook nội bộ có bảo vệ và phản hồi nhanh; có trạng thái INTERRUPTED.
- [ ] Xem riêng tư dùng URL có ký của CDN; không proxy video qua Java.
- [ ] Người xem đếm bằng heartbeat + Redis, broadcast gộp; live chat có slow mode, rate limit, moderation, gộp lô.
- [ ] Nhà cung cấp media đặt sau interface trong `client/`.