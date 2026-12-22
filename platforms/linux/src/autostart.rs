//! Whether the app opens, without a window, when the session starts.

use std::path::PathBuf;

use gtk::glib;

use crate::APP_ID;

fn file() -> PathBuf {
    glib::user_config_dir().join("autostart").join(format!("{APP_ID}.desktop"))
}

/// Flatpak keeps the app away from the folder that the desktop reads.
pub fn is_possible() -> bool {
    std::env::var_os("FLATPAK_ID").is_none()
}

pub fn is_on() -> bool {
    file().exists()
}

pub fn set(on: bool) -> std::io::Result<()> {
    if !on {
        return std::fs::remove_file(file());
    }
    let app = quote(&std::env::current_exe()?.to_string_lossy());
    let entry = format!("[Desktop Entry]\nType=Application\nName=Nearlane\nIcon={APP_ID}\nExec={app} --background\n");
    std::fs::create_dir_all(file().with_file_name(""))?;
    std::fs::write(file(), entry)
}

/// As the Desktop Entry Specification wants it in `Exec`.
fn quote(argument: &str) -> String {
    let mut quoted = String::from("\"");
    for c in argument.chars() {
        match c {
            // Escaped once for the quotes and once more for being a string.
            '\\' => quoted.push_str(r"\\\\"),
            '"' | '`' | '$' => quoted.extend([r"\\", c.encode_utf8(&mut [0; 4])]),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted + "\""
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_quoted_for_desktop_entries() {
        assert_eq!(quote("/home/a b/nearlane-linux"), "\"/home/a b/nearlane-linux\"");
        assert_eq!(quote(r#"/a"b$c%d\e"#), r#""/a\\"b\\$c%%d\\\\e""#);
    }
}
