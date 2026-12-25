//! Gzip for the API's JSON answers, to a client that takes it.
//!
//! A history chart is hundreds of KiB of JSON, a quarter of that or less
//! compressed, and a phone reads it over its radio. Only answers that are
//! whole already: a file, an event stream and a relay go out as they come, and
//! what they carry is often compressed itself.
//!
//! The size of a compressed answer tells nobody what is in it (BREACH): that
//! takes requests another site's page makes in the user's name, and the API
//! takes a bearer token, never a cookie.

use std::io::Write;

use flate2::{Compression, write::GzEncoder};
use ntex::http::body::{Body, ResponseBody};
use ntex::http::header::{self, HeaderMap, HeaderValue};
use ntex::service::{Ctx, Middleware, Service};
use ntex::util::Bytes;
use ntex::web::{WebRequest, WebResponse};

use super::assets::accepts;

/// Below this the answer is one packet either way.
const MIN_SIZE: usize = 1024;

pub struct Compress;

impl<S, St> Middleware<S, St> for Compress {
    type Service = CompressService<S>;

    fn create(&self, _: &St, service: S) -> Self::Service {
        CompressService { service }
    }
}

pub struct CompressService<S> {
    service: S,
}

impl<S, St, In> Service<St, WebRequest<In>> for CompressService<S>
where
    S: Service<St, WebRequest<In>, Res = WebResponse>,
{
    type Res = WebResponse;
    type Error = S::Error;

    ntex::forward_bind!(St, service);
    ntex::forward_ready!(St, service);
    ntex::forward_shutdown!(St, service);

    async fn call(&self, req: WebRequest<In>, ctx: Ctx<'_, Self, St>) -> Result<WebResponse, Self::Error> {
        // One list, on however many lines.
        let offered: Vec<_> =
            req.headers().get_all(header::ACCEPT_ENCODING).filter_map(|v| v.to_str().ok()).collect();
        let accepted = accepts(&offered.join(","), "gzip");
        let res = ctx.call(&self.service, req).await?;
        if !is_json(res.headers()) || res.headers().contains_key(header::CONTENT_ENCODING) {
            return Ok(res);
        }
        Ok(res.map_body(|head, body| {
            let bytes = match body {
                ResponseBody::Body(Body::Bytes(bytes)) | ResponseBody::Other(Body::Bytes(bytes))
                    if bytes.len() >= MIN_SIZE =>
                {
                    bytes
                }
                other => return other,
            };
            super::cors::append_vary(head.headers_mut(), "accept-encoding");
            if !accepted {
                return Body::Bytes(bytes).into();
            }
            match gzip(&bytes) {
                Ok(packed) if packed.len() < bytes.len() => {
                    let headers = head.headers_mut();
                    headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
                    headers.remove(header::CONTENT_LENGTH);
                    // RFC 9110 §8.8.3.3: a strong ETag cannot identify both
                    // identity and gzip representations.
                    if let Some(etag) = headers.get(header::ETAG).and_then(|v| v.to_str().ok())
                        && !etag.starts_with("W/")
                        && let Ok(weak) = HeaderValue::from_str(&format!("W/{etag}"))
                    {
                        headers.insert(header::ETAG, weak);
                    }
                    Body::Bytes(Bytes::from(packed)).into()
                }
                Ok(_) => Body::Bytes(bytes).into(),
                Err(e) => {
                    tracing::warn!("compressing an answer: {e}");
                    Body::Bytes(bytes).into()
                }
            }
        }))
    }
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|kind| kind.split(';').next().is_some_and(|k| k.trim().eq_ignore_ascii_case("application/json")))
}

/// At the fastest level: the machine has other work.
fn gzip(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut packed = GzEncoder::new(Vec::with_capacity(bytes.len() / 4), Compression::fast());
    packed.write_all(bytes)?;
    packed.finish()
}
