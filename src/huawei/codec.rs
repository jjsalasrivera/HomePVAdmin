//! Decodificación y codificación de registros Huawei.

pub fn u16_at(words: &[u16], index: usize) -> Option<u16> {
    words.get(index).copied()
}

pub fn i16_at(words: &[u16], index: usize) -> Option<i16> {
    words.get(index).map(|value| *value as i16)
}

pub fn u32_at(words: &[u16], index: usize) -> Option<u32> {
    let high = *words.get(index)? as u32;
    let low = *words.get(index + 1)? as u32;
    Some((high << 16) | low)
}

pub fn i32_at(words: &[u16], index: usize) -> Option<i32> {
    Some(u32_at(words, index)? as i32)
}

pub fn scaled_u16(words: &[u16], index: usize, scale: f64) -> Option<f64> {
    Some(u16_at(words, index)? as f64 / scale)
}

pub fn scaled_i16(words: &[u16], index: usize, scale: f64) -> Option<f64> {
    Some(i16_at(words, index)? as f64 / scale)
}

pub fn string_at(words: &[u16], index: usize, count: usize) -> Option<String> {
    let slice = words.get(index..index + count)?;
    let mut bytes = Vec::with_capacity(slice.len() * 2);
    for word in slice {
        bytes.extend_from_slice(&word.to_be_bytes());
    }
    if let Some(end) = bytes.iter().position(|byte| *byte == 0) {
        bytes.truncate(end);
    }
    let text = String::from_utf8_lossy(&bytes).trim().to_string();
    Some(text)
}

pub fn encode_i32_words(value: i32) -> [u16; 2] {
    let raw = value as u32;
    [(raw >> 16) as u16, raw as u16]
}

pub fn encode_u32_words(value: u32) -> [u16; 2] {
    [(value >> 16) as u16, value as u16]
}

pub fn encode_i16_word(value: i16) -> u16 {
    value as u16
}

pub fn encode_percent_tenths(percent: f64) -> u16 {
    let tenths = (percent * 10.0).round().clamp(0.0, 1000.0) as i16;
    tenths as u16
}

pub fn decode_percent_tenths(word: u16) -> f64 {
    (word as i16) as f64 / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_signed_and_unsigned() {
        let words = [0xFFFE, 0x0000, 0x00, 0x01];
        assert_eq!(i16_at(&words, 0), Some(-2));
        assert_eq!(u16_at(&words, 1), Some(0));
        assert_eq!(u32_at(&words, 2), Some(1));
    }

    #[test]
    fn decodes_scaled_values() {
        let words = [2334, 5005, 25];
        assert_eq!(scaled_u16(&words, 0, 10.0), Some(233.4));
        assert_eq!(scaled_u16(&words, 1, 100.0), Some(50.05));
        assert_eq!(scaled_i16(&words, 2, 10.0), Some(2.5));
    }

    #[test]
    fn decodes_strings() {
        let words = [
            u16::from_be_bytes(*b"SU"),
            u16::from_be_bytes(*b"N2"),
            u16::from_be_bytes([0, 0]),
        ];
        assert_eq!(string_at(&words, 0, 3).as_deref(), Some("SUN2"));
    }

    #[test]
    fn encodes_i32() {
        assert_eq!(encode_i32_words(3000), [0, 3000]);
        assert_eq!(encode_i32_words(-1), [0xFFFF, 0xFFFF]);
    }

    #[test]
    fn percent_round_trip() {
        let word = encode_percent_tenths(52.3);
        assert_eq!(decode_percent_tenths(word), 52.3);
    }
}
