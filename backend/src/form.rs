//! Forms that bring a file.

use axum::body::{Body, Bytes};
use axum::extract::multipart::MultipartRejection;
use axum::extract::{FromRequest, Multipart, Request};
use axum::http::header;
use futures_util::{stream, StreamExt};

/// Enough for the first boundary of a form, that has 70 characters at most.
const START: usize = 128;

/// A `Multipart` whose start has come. While it waits for the start, `multer` 3.1 refuses a
/// form whose end comes in the meantime (<https://github.com/rwf2/multer/issues/71>).
pub struct Form(pub Multipart);

/// In characters, as RFC 2046 says.
const MAX_BOUNDARY: usize = 70;

/// Of what describes each part, with the name of its file.
const MAX_HEAD: usize = 16 << 10;

/// What comes next in a form, in the order of `multer`.
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// The first boundary, whatever is before it.
    Start,
    /// The end of the line of a boundary.
    Line,
    /// The end of what describes a part.
    Head,
    /// The boundary after a content.
    Content,
}

/// Follows what is around the contents of a form. `multer` keeps it in memory whatever its
/// size, unlike the contents.
struct Heads {
    /// What comes after each content. The first one can have no line before it.
    boundary: Vec<u8>,
    stage: Stage,
    /// Bytes that came since the last content.
    size: usize,
    /// The end of what came, where a mark can have started.
    rest: Vec<u8>,
}

impl Heads {
    fn new(boundary: &str) -> Self {
        Self {
            boundary: format!("\r\n--{boundary}").into_bytes(),
            stage: Stage::Start,
            size: 0,
            rest: Vec::new(),
        }
    }

    /// Reads what comes next. Returns false once a head is too long.
    fn are_short(&mut self, part: &[u8]) -> bool {
        // Looking for a very long one in each small part would take long.
        if self.boundary.len() > MAX_BOUNDARY + 4 {
            return false;
        }
        let mut data = std::mem::take(&mut self.rest);
        data.extend_from_slice(part);
        let mut left = &data[..];
        loop {
            let (mark, next): (&[u8], _) = match self.stage {
                Stage::Start => (&self.boundary[2..], Stage::Line),
                Stage::Line => (b"\r\n", Stage::Head),
                Stage::Head => (b"\r\n\r\n", Stage::Content),
                Stage::Content => (&self.boundary, Stage::Line),
            };
            let found = memchr::memmem::find(left, mark);
            let read = match found {
                Some(at) => at + mark.len(),
                None => left.len().saturating_sub(mark.len() - 1),
            };
            if self.stage == Stage::Content {
                self.size = 0;
            } else {
                self.size += read;
                if self.size > MAX_HEAD {
                    return false;
                }
            }
            left = &left[read..];
            if found.is_none() {
                self.rest = left.to_vec();
                return true;
            }
            self.stage = next;
        }
    }
}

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
        let kind = head.headers.get(header::CONTENT_TYPE);
        let kind = kind.and_then(|kind| kind.to_str().ok());
        // `multer` reads it the same way, and refuses a form without it.
        let boundary = kind.and_then(|kind| multer::parse_boundary(kind).ok());
        let mut heads = Heads::new(&boundary.unwrap_or_default());
        let start = stream::iter([Ok(Bytes::from(start))].into_iter().chain(failure));
        let parts = start.chain(parts).map(move |part| {
            let part = part?;
            match heads.are_short(&part) {
                true => Ok(part),
                false => Err(axum::Error::new("the name of a part is too long")),
            }
        });
        let request = Request::from_parts(head, Body::from_stream(parts));
        Multipart::from_request(request, state).await.map(Self)
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::task::Poll;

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

    #[test]
    fn long_heads_are_refused_wherever_they_are_cut() {
        let head = |size: usize| {
            format!(
                "Content-Disposition: x; name=\"{}\"\r\n\r\n",
                "a".repeat(size)
            )
        };
        // The content can have ends of heads, and be long.
        let content = "b\r\n\r\n--lim".repeat(5000);
        let form = |size: usize| {
            format!(
                "--limit\r\n{}{content}\r\n--limit\r\n{}c\r\n--limit--\r\n",
                head(9),
                head(size)
            )
        };
        for (size, expected) in [(10_000, true), (20_000, false)] {
            for cut in [1, 7, 1000, 1 << 20] {
                let mut heads = Heads::new("limit");
                let form = form(size);
                let short = form
                    .as_bytes()
                    .chunks(cut)
                    .all(|part| heads.are_short(part));
                assert_eq!(short, expected, "{size} {cut}");
            }
        }
    }

    #[test]
    fn a_head_cannot_look_like_a_content() {
        let long = "a".repeat(20_000);
        let starts = [
            "--limit\r\n\r\n",
            "\r\n\r\n--limit\r\nX: ",
            "\r\n\r\n",
            "--limit   ",
            "--limit\r\nX: y\r\n\r\nc\r\n--limit\r\n\r\n",
        ];
        for start in starts {
            for cut in [1, 7, 1 << 20] {
                let mut heads = Heads::new("limit");
                let form = format!("{start}{long}");
                let mut parts = form.as_bytes().chunks(cut);
                assert!(!parts.all(|part| heads.are_short(part)), "{start:?} {cut}");
            }
        }
    }

    /// `Form` can go once this fails.
    #[test]
    fn a_boundary_that_is_too_long_is_refused() {
        let is_read = |length| Heads::new(&"a".repeat(length)).are_short(b"-");
        assert!(is_read(MAX_BOUNDARY));
        assert!(!is_read(MAX_BOUNDARY + 1));
    }

    #[tokio::test]
    async fn multer_still_needs_it() {
        let mut form = Multipart::from_request(request(FORM.len()), &())
            .await
            .unwrap();
        assert!(form.next_field().await.is_err());
    }
}
