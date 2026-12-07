//! File kind and size labels for saved files and other file views.

/// "Image" for image files, "File" for anything else.
pub fn kind_label(content_type: &str) -> &'static str {
    if content_type.starts_with("image/") {
        "Image"
    } else {
        "File"
    }
}

/// The size in whole kilobytes, rounded up, as the web's upload line shows it.
pub fn size_label(bytes: u64) -> String {
    format!("{} KB", bytes.div_ceil(1024))
}
