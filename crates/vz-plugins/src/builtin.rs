//! Plugins que vêm com o programa (os arquivos de `plugins/` do repositório).
//! Um arquivo com o mesmo `id` na pasta de plugins do usuário os substitui.

pub const SOURCES: &[(&str, &str)] = &[
    ("dropbox.js", include_str!("../../../plugins/dropbox.js")),
    (
        "googledrive.js",
        include_str!("../../../plugins/googledrive.js"),
    ),
    (
        "mediafire.js",
        include_str!("../../../plugins/mediafire.js"),
    ),
    (
        "pixeldrain.js",
        include_str!("../../../plugins/pixeldrain.js"),
    ),
    (
        "wetransfer.js",
        include_str!("../../../plugins/wetransfer.js"),
    ),
];

#[cfg(test)]
mod tests;
