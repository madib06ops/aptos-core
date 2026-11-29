// Copyright (c) Aptos Foundation
// Licensed pursuant to the Innovation-Enabling Source Code License, available at https://github.com/aptos-labs/aptos-core/blob/main/LICENSE

use bytes::Bytes;
use futures::{Stream, StreamExt};

/// Error returned by [`read_body_with_cap`].
#[derive(Debug)]
pub enum CappedBodyError<E> {
    /// The body grew past the cap, so the read was abandoned.
    Exceeded,
    /// The underlying stream failed.
    Stream(E),
}

/// Reads a response body into memory, enforcing `max_file_size_bytes` as the
/// chunks arrive.
///
/// Callers also check the size before fetching, but that check only sees the
/// `Content-Length` of a HEAD request, which the origin controls and can omit
/// or understate, so the body has to be capped while it is read as well.
pub async fn read_body_with_cap<S, E>(
    stream: S,
    max_file_size_bytes: u32,
) -> Result<Vec<u8>, CappedBodyError<E>>
where
    S: Stream<Item = Result<Bytes, E>>,
{
    let max_file_size_bytes = max_file_size_bytes as usize;
    let mut body = Vec::new();
    let mut stream = Box::pin(stream);

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(CappedBodyError::Stream)?;
        if body.len().saturating_add(chunk.len()) > max_file_size_bytes {
            return Err(CappedBodyError::Exceeded);
        }
        body.extend_from_slice(&chunk);
    }

    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::stream;
    use std::io::Error;

    const MAX_FILE_SIZE_BYTES: u32 = 16;

    fn body_of(chunk_sizes: &[usize]) -> impl Stream<Item = Result<Bytes, Error>> {
        stream::iter(
            chunk_sizes
                .iter()
                .map(|size| Ok(Bytes::from(vec![b'a'; *size])))
                .collect::<Vec<_>>(),
        )
    }

    #[tokio::test]
    async fn test_body_under_cap_is_read_in_full() {
        let body = read_body_with_cap(body_of(&[4, 4, 4]), MAX_FILE_SIZE_BYTES)
            .await
            .unwrap();
        assert_eq!(body, vec![b'a'; 12]);
    }

    #[tokio::test]
    async fn test_body_exactly_at_cap_is_accepted() {
        let body = read_body_with_cap(body_of(&[8, 8]), MAX_FILE_SIZE_BYTES)
            .await
            .unwrap();
        assert_eq!(body.len(), MAX_FILE_SIZE_BYTES as usize);
    }

    /// A response that omits or understates `Content-Length` gets past the
    /// pre-fetch check, so the cap has to hold on the accumulated body even
    /// when no single chunk is oversize.
    #[tokio::test]
    async fn test_body_over_cap_is_rejected_across_small_chunks() {
        let err = read_body_with_cap(body_of(&[1; 32]), MAX_FILE_SIZE_BYTES)
            .await
            .unwrap_err();
        assert!(matches!(err, CappedBodyError::Exceeded));
    }

    #[tokio::test]
    async fn test_single_oversize_chunk_is_rejected() {
        let err = read_body_with_cap(
            body_of(&[MAX_FILE_SIZE_BYTES as usize + 1]),
            MAX_FILE_SIZE_BYTES,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, CappedBodyError::Exceeded));
    }

    #[tokio::test]
    async fn test_zero_cap_rejects_any_body() {
        let err = read_body_with_cap(body_of(&[1]), 0).await.unwrap_err();
        assert!(matches!(err, CappedBodyError::Exceeded));
    }

    #[tokio::test]
    async fn test_stream_error_is_surfaced() {
        let body = stream::iter(vec![
            Ok(Bytes::from_static(b"a")),
            Err(Error::other("connection reset")),
        ]);
        let err = read_body_with_cap(body, MAX_FILE_SIZE_BYTES)
            .await
            .unwrap_err();
        assert!(matches!(err, CappedBodyError::Stream(_)));
    }
}
