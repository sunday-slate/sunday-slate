// ── Free helpers ──

use std::time::Duration;

use sqlx::SqlitePool;

use crate::Db;
use crate::mail::Mailer;
use crate::tests::TestApp;
use axum_test::multipart::{MultipartForm, Part};
use image::{DynamicImage, ImageFormat, RgbImage};
use std::io::Cursor;

/// A `Mailer` whose `send` always fails (invalid From address).
pub fn failing_mailer() -> Mailer {
    let smtp = crate::mail::transport::SmtpConfig {
        host: "localhost".to_string(),
        port: 587,
        username: "user".to_string(),
        password: utils::Secret::new("pass"),
    };
    let transport = crate::mail::transport::build_transport(&smtp).expect("build smtp transport");
    Mailer::Smtp {
        transport,
        default_from: "not-a-valid-from".to_string(),
    }
}

/// Captured mail once a detached send task (e.g. a password reset) has run,
/// or whatever is there after two seconds.
pub async fn wait_for_mail(mailer: &Mailer) -> Vec<crate::mail::OutgoingEmail> {
    let mut emails = mailer.all();
    for _ in 0..200 {
        if !emails.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        emails = mailer.all();
    }
    emails
}

/// The admin page for player images once its background fetch has reported, or whatever it shows
/// after two seconds.
pub async fn wait_for_avatar_report(app: &TestApp) -> String {
    let mut page = app.get("/admin/avatars").await.text();
    for _ in 0..200 {
        if page.contains("Last fetch completed") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        page = app.get("/admin/avatars").await.text();
    }
    page
}

/// A value as it appears in rendered HTML.
///
/// Templates escape what they interpolate, so asserting a raw string appears in
/// a page body is only right until the value contains a character that escapes.
/// Faker names do: `CompanyName()` produces "O'Conner, Kertzmann and Osinski",
/// and askama renders the apostrophe as `&#x27;` — which made two tests fail
/// intermittently, on nothing but the luck of the generated name.
///
/// Uses askama's own escaper rather than a hand-rolled one, so the expectation
/// cannot drift from the renderer.
pub fn as_rendered(value: &str) -> String {
    use askama::filters::{Html, escape};
    escape(value, Html)
        .expect("escape is infallible")
        .to_string()
}

/// The text of every element that matches the CSS selector, in page order, with
/// whitespace collapsed. Select by id or attribute: classes change with the design.
pub fn texts(html: &str, selector: &str) -> Vec<String> {
    let parsed = scraper::Selector::parse(selector).expect("a valid selector");
    scraper::Html::parse_document(html)
        .select(&parsed)
        .map(|element| {
            let text: String = element.text().collect();
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .collect()
}

/// The text of the only element that matches.
pub fn text_of(html: &str, selector: &str) -> String {
    let mut found = texts(html, selector);
    assert_eq!(found.len(), 1, "{selector} finds {found:?} in {html}");
    found.remove(0)
}

/// Return the rendered list item containing `needle`.
pub fn list_item_containing<'a>(html: &'a str, needle: &str) -> &'a str {
    let marker = html
        .find(needle)
        .unwrap_or_else(|| panic!("needle not found in rendered HTML: {needle}"));
    let start = html[..marker]
        .rfind("<li")
        .unwrap_or_else(|| panic!("list item not found for: {needle}"));
    let end = marker
        + html[marker..]
            .find("</li>")
            .map(|offset| offset + "</li>".len())
            .unwrap_or_else(|| panic!("list item does not close for: {needle}"));
    &html[start..end]
}

/// The text between `marker` and the next `end`.
pub fn text_after<'a>(html: &'a str, marker: &str, end: &str) -> &'a str {
    let start = html
        .find(marker)
        .unwrap_or_else(|| panic!("missing {marker:?}"))
        + marker.len();
    let rest = &html[start..];
    let stop = rest
        .find(end)
        .unwrap_or_else(|| panic!("unterminated {marker:?}"));
    &rest[..stop]
}

/// The points a player card shows.
pub fn card_points(card: &str) -> String {
    let whole = text_after(card, r#"class="pick-pts-whole">"#, "</span>");
    let dec = text_after(card, r#"class="pick-pts-dec">"#, "</span>");
    format!("{whole}{dec}")
}

/// Build a URL-encoded form body from key-value pairs.
/// Percent-encodes keys and values per RFC 3986.
pub fn form_body(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs.iter().copied())
        .finish()
}

/// The app's own database handle on the file `#[sqlx::test]` made.
pub async fn open_db(pool: &SqlitePool) -> Db {
    let options = pool.connect_options();
    let file = options.get_filename().display();
    Db::open(&format!("sqlite://{file}"))
        .await
        .expect("open the test database")
}

/// A solid PNG of the given size.
pub fn png_bytes(w: u32, h: u32) -> Vec<u8> {
    let img = DynamicImage::ImageRgb8(RgbImage::new(w, h));
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png).expect("encode");
    buf.into_inner()
}

/// A multipart form with `bytes` as the `logo` file part.
pub fn logo_form(bytes: Vec<u8>) -> MultipartForm {
    MultipartForm::new().add_part(
        "logo",
        Part::bytes(bytes)
            .file_name("logo.png")
            .mime_type("image/png"),
    )
}

/// The value of the last `name="..."` attribute before the first `marker`.
/// The marker pins the lookup to one element, so unrelated elements added
/// elsewhere on the page cannot change which attribute is read.
pub fn attr_before(html: &str, name: &str, marker: &str) -> String {
    let end = html
        .find(marker)
        .unwrap_or_else(|| panic!("missing marker {marker} in {html}"));
    let attr = format!("{name}=\"");
    let start = html[..end]
        .rfind(&attr)
        .unwrap_or_else(|| panic!("missing {name} attribute before {marker} in {html}"));
    let value = &html[start + attr.len()..];
    value[..value.find('"').expect("closing attribute quote")].to_string()
}

/// The `href` of the last link before `marker`.
pub fn href_before(html: &str, marker: &str) -> String {
    attr_before(html, "href", marker)
}

/// The `token` query value of the first invite accept link in `html`.
pub fn invite_token_in(html: &str) -> String {
    const PREFIX: &str = "/invite?token=";
    let start = html
        .find(PREFIX)
        .unwrap_or_else(|| panic!("missing accept link in {html}"))
        + PREFIX.len();
    let rest = &html[start..];
    rest[..rest
        .find(['"', '&', '<'])
        .expect("accept link is delimited")]
        .to_string()
}
