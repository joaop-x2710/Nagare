pub mod host;
pub mod mpv;

/// Pipe do IPC do mpv desta instância do Nagare.
pub fn pipe_name() -> String {
    format!(r"\\.\pipe\nagare-{}", std::process::id())
}
