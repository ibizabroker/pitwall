use pitwall_core::units::Bytes;

pub fn memory(bytes: Bytes) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = bytes.0 as f64 / MB;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantities_use_plain_units() {
        assert_eq!(memory(Bytes(412 * 1024 * 1024)), "412 MB");
        assert_eq!(memory(Bytes(1288 * 1024 * 1024)), "1.3 GB");
    }
}
