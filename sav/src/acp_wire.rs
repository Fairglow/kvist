use serde::de::DeserializeOwned;

pub(crate) const MAX_FRAME_BYTES: usize = 128 * 1024;

pub(crate) enum FrameError {
    Oversized,
    Malformed,
}

pub(crate) fn decode<T: DeserializeOwned>(record: &[u8]) -> Result<T, FrameError> {
    let record = record.strip_suffix(b"\r").unwrap_or(record);
    if record.len() > MAX_FRAME_BYTES {
        return Err(FrameError::Oversized);
    }
    if record.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
        return Err(FrameError::Malformed);
    }
    serde_json::from_slice(record).map_err(|_| FrameError::Malformed)
}
