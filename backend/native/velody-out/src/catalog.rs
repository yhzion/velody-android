//! What `backend/stage/catalog.py` asks of Melon: one list of an artist's songs. What the page says is `velody_logic::catalog`,
//! keeping it `velody_store::dances`.

use velody_logic::catalog::{Order, Unasked, list_url};

use crate::net::{self, BROWSER, Headers, HttpReq, OutError};

/// Between two groups; asked faster for long, Melon answers 406.
pub const PACE: std::time::Duration = std::time::Duration::from_secs(2);

/// The page of one list of an artist.
///
/// # Errors
///
/// When Melon cannot be reached or refuses.
pub async fn page(order: Order, artist: i64) -> Result<Vec<u8>, Unasked> {
    let mut headers = Headers::default();
    headers.set("User-Agent", BROWSER);
    headers.set("Referer", "https://www.melon.com/");
    let request = HttpReq { url: list_url(order, artist).into(), headers, timeout_s: 15.0, error_body: false, ..HttpReq::default() };
    net::http_bytes(request).await.map_err(|why| {
        let code = if let OutError::HttpStatus { status, .. } = why { Some(status) } else { None };
        Unasked { code, why: why.to_string() }
    })
}
