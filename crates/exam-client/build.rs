/// Lệnh mà giao diện gọi được. Khai báo trong app manifest nên mỗi lệnh cần quyền riêng,
/// và chỉ cửa sổ "main" được cấp quyền (capabilities/main.json). Trang thi (web từ xa) không gọi được lệnh nào.
const COMMANDS: &[&str] = &[
    "app_info",
    "login",
    "logout",
    "list_exams",
    "start_exam",
    "relogin",
    "exit_exam",
    "focus_exam",
    "open_ide",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("tauri build");
}
