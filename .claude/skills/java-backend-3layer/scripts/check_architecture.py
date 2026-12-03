#!/usr/bin/env python3
"""
Kiểm tra code Java Spring Boot có tuân thủ kiến trúc của skill java-backend-3layer.

Cách dùng:
    python3 check_architecture.py <đường dẫn src/main/java hoặc thư mục gốc dự án>

Mô hình: INBOUND (controller, websocket/handler, messaging/consumer, job)
      -> SERVICE (service + service/impl, converts được service gọi)
      -> OUTBOUND (repository, cache, messaging/publisher, websocket/notifier, client)

Exit code 0 nếu không có ERROR, 1 nếu có. WARNING không làm fail.
Đây là kiểm tra tĩnh dựa trên import/regex; bản chính thức nên dùng ArchUnit (xem references/testing.md).
"""
import re
import sys
from pathlib import Path

# tên thư mục -> layer
DIR_LAYER = {
    "controller": "controller", "controllers": "controller",
    "handler": "ws_handler", "handlers": "ws_handler",
    "consumer": "consumer", "consumers": "consumer",
    "listener": "consumer", "listeners": "consumer",
    "job": "job", "jobs": "job", "scheduler": "job",
    "service": "service", "services": "service",
    "repository": "repository", "repositories": "repository",
    "converts": "converts", "converters": "converts",
    "cache": "cache",
    "publisher": "publisher", "publishers": "publisher",
    "notifier": "notifier", "notifiers": "notifier",
    "client": "client", "clients": "client",
    "exceptions": "exceptions", "exception": "exceptions",
    "config": "config", "configuration": "config",
    "security": "security",
    "entity": "entity", "entities": "entity", "domain": "entity",
    "interceptor": "websocket", "websocket": "websocket",
}

INBOUND = {"controller", "ws_handler", "consumer", "job"}
OUTBOUND = {"repository", "cache", "publisher", "notifier", "client"}

INFRA_IMPORTS = [
    (r"^org\.springframework\.kafka", "Kafka chỉ dùng trong messaging/"),
    (r"^org\.apache\.kafka", "Kafka chỉ dùng trong messaging/"),
    (r"^org\.springframework\.amqp", "RabbitMQ chỉ dùng trong messaging/"),
    (r"^org\.springframework\.data\.redis", "Redis chỉ dùng trong cache/"),
    (r"^org\.redisson", "Redis chỉ dùng trong cache/"),
    (r"^org\.springframework\.messaging\.simp", "WebSocket chỉ dùng trong websocket/"),
    (r"^org\.springframework\.web\.client", "Gọi HTTP ngoài chỉ dùng trong client/"),
]

findings = []


def add(level, path, line, msg):
    findings.append((level, path, line, msg))


def detect_layer(parts):
    for i, p in enumerate(parts):
        if p == "model" and i + 1 < len(parts):
            return "model", parts[i + 1]
    for p in reversed(parts):
        if p in DIR_LAYER:
            return DIR_LAYER[p], None
    return None, None


def imports_of(text):
    return [(m.group(1), text[: m.start()].count("\n") + 1)
            for m in re.finditer(r"^\s*import\s+(?:static\s+)?([\w.*]+)\s*;", text, re.M)]


def line_of(text, idx):
    return text[:idx].count("\n") + 1


EXTERNAL_PREFIXES = ("java.", "javax.", "jakarta.", "org.", "com.fasterxml", "tools.", "io.", "net.", "lombok")


def is_internal(imp):
    """Import thuộc chính dự án (không phải thư viện) — dùng cho các luật theo tên package."""
    return not imp.startswith(EXTERNAL_PREFIXES)


def forbid(path, imps, patterns, label):
    for imp, ln in imps:
        for pat, reason in patterns:
            # Luật viết dạng ".service." chỉ áp dụng cho package nội bộ,
            # tránh bắt nhầm org.springframework.web.service.annotation
            if pat.startswith(r"\.") and not is_internal(imp):
                continue
            if re.search(pat, imp):
                add("ERROR", path, ln, f"{label} không được import '{imp}' ({reason})")


def check_file(path: Path, root: Path):
    text = path.read_text(encoding="utf-8", errors="replace")
    rel = path.relative_to(root)
    parts = list(rel.parts[:-1])
    layer, sub = detect_layer(parts)
    imps = imports_of(text)
    cls = path.stem
    rp = str(rel)

    # ---------- Vị trí file theo tên/annotation ----------
    if cls.endswith("Request") and not (layer == "model" and sub == "requests"):
        add("ERROR", rp, 1, f"Class Request '{cls}' phải nằm trong model/requests")
    if re.search(r"(Dto|DTO)$", cls) and not (layer == "model" and sub == "dto"):
        add("ERROR", rp, 1, f"Class DTO '{cls}' phải nằm trong model/dto")
    if cls.endswith("Response") and not (layer == "model" and sub == "response"):
        add("ERROR", rp, 1, f"Class Response '{cls}' phải nằm trong model/response")
    if cls.endswith("Event") and layer is None:
        add("WARNING", rp, 1, f"Class Event '{cls}' nên nằm trong model/event")
    if re.search(r"(Converter|Mapper)$", cls) and layer not in ("converts", "config"):
        add("ERROR", rp, 1, f"Converter '{cls}' phải nằm trong converts/")
    if cls.endswith("Exception") and layer != "exceptions":
        add("ERROR", rp, 1, f"Exception '{cls}' phải nằm trong exceptions/")
    if re.search(r"@(RestControllerAdvice|ControllerAdvice)\b", text) and layer != "exceptions":
        add("ERROR", rp, 1, "Exception handler phải nằm trong exceptions/")
    if re.search(r"@KafkaListener|@RabbitListener", text) and layer != "consumer":
        add("ERROR", rp, 1, "Listener của broker phải nằm trong messaging/consumer")
    if re.search(r"@MessageMapping\b", text) and layer != "ws_handler":
        add("ERROR", rp, 1, "@MessageMapping phải nằm trong websocket/handler")

    # ---------- Toàn cục ----------
    for m in re.finditer(r"new\s+ModelMapper\s*\(", text):
        if layer != "config":
            add("ERROR", rp, line_of(text, m.start()), "Không 'new ModelMapper()' ngoài config/ — inject bean")
    for m in re.finditer(r"@Autowired\s+(private|protected|public)?\s*[\w<>, ?]+\s+\w+\s*;", text):
        add("WARNING", rp, line_of(text, m.start()),
            "Field injection — dùng constructor injection (@RequiredArgsConstructor + final)")
    for m in re.finditer(r"throw\s+new\s+RuntimeException\s*\(", text):
        add("ERROR", rp, line_of(text, m.start()), "Không ném RuntimeException trần — dùng exception trong exceptions/")
    for m in re.finditer(r"catch\s*\(\s*(Exception|Throwable)\s+\w+\s*\)\s*\{\s*\}", text):
        add("ERROR", rp, line_of(text, m.start()), "Nuốt exception (catch rỗng)")
    for m in re.finditer(r"\.printStackTrace\s*\(|System\.out\.print", text):
        add("WARNING", rp, line_of(text, m.start()), "Dùng logger thay vì printStackTrace()/System.out")
    for m in re.finditer(r"Thread\.sleep\s*\(", text):
        if layer in INBOUND or layer == "service":
            add("WARNING", rp, line_of(text, m.start()), "Thread.sleep trong luồng xử lý — xem lại thiết kế")

    # ---------- Inbound ----------
    if layer in INBOUND:
        forbid(rp, imps, [
            (r"\.repository\.|\.repositories\.", "inbound chỉ gọi service"),
            (r"\.converts\.", "converter chỉ được gọi ở service"),
            (r"^org\.modelmapper", "chuyển đổi phải nằm trong converts/"),
            (r"\.entity\.(?!enums\.)|\.entities\.", "inbound không làm việc với Entity"),
            (r"^jakarta\.persistence|^javax\.persistence", "không dùng JPA ở inbound"),
            (r"\.service\.impl\.", "phụ thuộc interface service, không phụ thuộc impl (DIP)"),
        ], "Inbound")
        for m in re.finditer(r"@(RequestBody|ModelAttribute|Payload)\b", text):
            window = text[max(0, m.start() - 60): m.end() + 60]
            if not re.search(r"@Valid(ated)?\b", window):
                add("ERROR", rp, line_of(text, m.start()), f"@{m.group(1)} thiếu @Valid")

    if layer in ("controller", "ws_handler"):
        for m in re.finditer(r"\btry\s*\{", text):
            add("ERROR", rp, line_of(text, m.start()),
                "Inbound không try/catch — để GlobalExceptionHandler / error handler xử lý")
        for m in re.finditer(r"ApiResponse\s*\.\s*fail\s*\(", text):
            add("ERROR", rp, line_of(text, m.start()),
                "Inbound không tự trả ApiResponse.fail — ném exception từ service")
        if re.search(r"@Scheduled\b", text):
            add("ERROR", rp, 1, "@Scheduled không đặt ở controller/handler — dùng job/")

    # ---------- Service ----------
    if layer == "service":
        forbid(rp, imps, INFRA_IMPORTS + [
            (r"^org\.springframework\.http\.ResponseEntity", "service không biết HTTP"),
            (r"^org\.springframework\.web\.bind\.annotation", "service không biết HTTP"),
            (r"^jakarta\.servlet|^javax\.servlet", "service không biết HTTP"),
            (r"\.model\.response\.ApiResponse$", "controller mới bọc ApiResponse"),
            (r"\.controller\.|\.controllers\.", "phụ thuộc ngược layer"),
            (r"^org\.modelmapper", "gọi converter thay vì dùng ModelMapper trực tiếp"),
            (r"^org\.springframework\.data\.jpa\.repository\.Query$", "query phải nằm trong repository"),
            (r"^jakarta\.persistence\.(EntityManager|Query|TypedQuery|criteria)", "query phải nằm trong repository"),
            (r"^org\.springframework\.jdbc\.core\.JdbcTemplate", "query phải nằm trong repository"),
        ], "Service")
        is_class = re.search(r"\bclass\s+" + re.escape(cls) + r"\b", text)
        is_interface = re.search(r"\binterface\s+" + re.escape(cls) + r"\b", text)
        if is_class and re.search(r"@Service\b", text) and not re.search(r"\bimplements\s+[\w, <>]*Service\b", text):
            add("ERROR", rp, 1, f"'{cls}' phải implements một Service interface (DIP)")
        if is_class and "impl" not in parts:
            add("WARNING", rp, 1, "Implementation service nên đặt trong service/impl")
        if is_interface and "impl" in parts:
            add("WARNING", rp, 1, "Interface service nên đặt trong service/, không phải service/impl")
        for m in re.finditer(r"catch\s*\(\s*Exception\s+\w+\s*\)", text):
            add("WARNING", rp, line_of(text, m.start()), "catch (Exception) trong service — có đang che lỗi không?")
        for m in re.finditer(r"ApiResponse\s*\.\s*(fail|success)\s*\(", text):
            add("ERROR", rp, line_of(text, m.start()), "Service không tạo ApiResponse")

    # ---------- Repository ----------
    if layer == "repository":
        forbid(rp, imps, [
            (r"\.service\.|\.services\.", "repository không gọi service"),
            (r"\.controller\.|\.controllers\.", "phụ thuộc ngược layer"),
            (r"\.converts\.", "repository không chuyển đổi dữ liệu"),
            (r"\.model\.requests\.", "repository không nhận Request — truyền tham số đơn giản"),
            (r"\.model\.response\.", "repository không trả Response"),
            (r"^org\.modelmapper", "repository không chuyển đổi dữ liệu"),
        ], "Repository")

    # ---------- Outbound khác ----------
    if layer in ("cache", "publisher", "notifier", "client"):
        forbid(rp, imps, [
            (r"\.service\.(?!.*Event)|\.services\.", "outbound không gọi service"),
            (r"\.controller\.|\.controllers\.", "phụ thuộc ngược layer"),
        ], "Outbound")

    # ---------- Converts ----------
    if layer == "converts":
        forbid(rp, imps, [
            (r"\.repository\.|\.repositories\.", "service lấy dữ liệu rồi truyền vào converter"),
            (r"\.service\.|\.services\.", "converter không gọi service"),
            (r"\.controller\.|\.controllers\.", "phụ thuộc ngược layer"),
        ], "Converter")

    # ---------- model ----------
    if layer == "model":
        forbid(rp, imps, [
            (r"\.repository\.|\.service\.|\.controller\.|\.converts\.", "model chỉ chứa dữ liệu"),
        ], "Model")
        if sub == "requests":
            if not any(i.startswith(("jakarta.validation", "javax.validation")) for i, _ in imps):
                add("WARNING", rp, 1, "Request không có annotation validation nào")
            if re.search(r"\brecord\s+" + re.escape(cls), text):
                add("ERROR", rp, 1, "Request dùng record — ModelMapper không map được; dùng class Lombok")
        if sub in ("requests", "response", "dto") and re.search(r"^\s*@Entity\b", text, re.M):
            add("ERROR", rp, 1, "Entity không được đặt trong model/")

    # ---------- Entity ----------
    if layer == "entity":
        if re.search(r"^\s*@Data\b", text, re.M) and re.search(r"@Entity\b", text):
            add("WARNING", rp, 1, "Không dùng @Data trên entity — dùng @Getter @Setter")
        for m in re.finditer(r"@(ManyToOne|OneToOne)\b(\s*\(([^)]*)\))?", text):
            if "LAZY" not in (m.group(3) or ""):
                add("WARNING", rp, line_of(text, m.start()), f"@{m.group(1)} nên khai báo fetch = FetchType.LAZY")


def main():
    if len(sys.argv) != 2:
        print(__doc__)
        sys.exit(2)
    root = Path(sys.argv[1]).resolve()
    java_root = root / "src" / "main" / "java" if (root / "src" / "main" / "java").is_dir() else root
    files = [f for f in sorted(java_root.rglob("*.java"))
             if not re.search(r"(Test|Tests|IT)$", f.stem) and "/test/" not in str(f)]
    if not files:
        print(f"Không tìm thấy file .java trong {java_root}")
        sys.exit(2)

    for f in files:
        check_file(f, java_root)

    errors = [x for x in findings if x[0] == "ERROR"]
    warnings = [x for x in findings if x[0] == "WARNING"]
    for level, fp, ln, msg in sorted(findings, key=lambda x: (x[1], x[2])):
        print(f"[{level}] {fp}:{ln} — {msg}")
    print(f"\nĐã quét {len(files)} file: {len(errors)} ERROR, {len(warnings)} WARNING")
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()