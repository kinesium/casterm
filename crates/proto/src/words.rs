//! Numbers as people read them.

/// A size, given in bytes.
pub fn size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} B"),
        1000..1_000_000 => format!("{:.1} KB", bytes as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

#[cfg(test)]
mod tests {
    use super::size;

    #[test]
    fn a_size_has_the_unit_it_is_read_best_in() {
        let sizes = [size(0), size(999), size(1000), size(70_500_000), size(1_940_000_000)];
        assert_eq!(sizes, ["0 B", "999 B", "1.0 KB", "70.5 MB", "1.9 GB"]);
    }
}
