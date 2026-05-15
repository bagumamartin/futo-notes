const COMMANDS: &[&str] = &[
    "enable_background_sync",
    "disable_background_sync",
    "get_background_sync_status",
    "trigger_background_sync",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .ios_path("ios")
        .build();
}
