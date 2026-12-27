//! Forms that bring a file.

use axum::body::{Body, Bytes};
use axum::extract::multipart::MultipartRejection;
use axum::extract::{FromRequest, Multipart, Request};
use futures_util::{stream, StreamExt};

/// Enough for the first boundary of a form, that has 70 characters at most.
const START: usize = 128;

/// A `Multipart` whose start has come. While it waits for the start, `multer` 3.1 refuses a
/// form whose end comes in the meantime (<https://github.com/rwf2/multer/issues/71>).
pub struct Form(pub Multipart);

#[axum::async_trait]
impl<S: Send + Sync> FromRequest<S> for Form {
    type Rejection = MultipartRejection;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let (head, body) = request.into_parts();
        let mut parts = body.into_data_stream();
        let mut start = Vec::new();
        let mut failure = None;
        while start.len() < START {
            match parts.next().await {
                Some(Ok(part)) => start.extend_from_slice(&part),
                Some(Err(e)) => {
                    failure = Some(Err(e));
                    break;
                }
                None => break,
            }
        }
        let start = stream::iter([Ok(Bytes::from(start))].into_iter().chain(failure));
        let request = Request::from_parts(head, Body::from_stream(start.chain(parts)));
        Multipart::from_request(request, state).await.map(Self)
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::task::Poll;

    use axum::http::header;

    use super::*;

    const FORM: &str = "--limit\r\nContent-Disposition: form-data; name=\"file\"; \
        filename=\"a.epub\"\r\n\r\ncontent\r\n--limit--\r\n";

    /// A form in parts of this size, that are not there yet the first time.
    fn request(size: usize) -> Request {
        let mut parts: Vec<_> = FORM.as_bytes().chunks(size).rev().collect();
        let mut is_there = false;
        let body = stream::poll_fn(move |cx| {
            if !is_there {
                is_there = true;
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            Poll::Ready(parts.pop().map(Ok::<_, Infallible>))
        });
        Request::builder()
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=limit")
            .body(Body::from_stream(body))
            .unwrap()
    }

    #[tokio::test]
    async fn a_form_that_comes_late_is_read() {
        for size in [1, 5, 8, 60, FORM.len()] {
            let Form(mut form) = Form::from_request(request(size), &()).await.unwrap();
            let file = form.next_field().await.unwrap().unwrap();
            assert_eq!(file.file_name(), Some("a.epub"));
            assert_eq!(file.bytes().await.unwrap(), "content", "{size}");
            assert!(form.next_field().await.unwrap().is_none());
        }
    }

    /// `Form` can go once this fails.
    #[tokio::test]
    async fn multer_still_needs_it() {
        let mut form = Multipart::from_request(request(FORM.len()), &())
            .await
            .unwrap();
        assert!(form.next_field().await.is_err());
    }
}
