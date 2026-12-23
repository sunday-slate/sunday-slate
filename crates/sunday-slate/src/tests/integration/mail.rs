use axum_test::TestResponse;
use http::StatusCode;

use crate::mail::OutgoingEmail;
use crate::tests::TestApp;
use crate::tests::factories::{self, UserOptions};
use crate::tests::utils::*;

fn test_email(subject: &str) -> OutgoingEmail {
    OutgoingEmail {
        from: "test@example.com".to_string(),
        to: "user@example.com".to_string(),
        subject: subject.to_string(),
        html: format!("<p>{subject}</p>"),
        text: subject.to_string(),
    }
}

#[tokio::test]
async fn dev_inbox_shows_empty_state() {
    let app = TestApp::new().await;
    app.login_admin().await;

    let response = app.get("/_dev/mail").await;

    response.assert_status_ok();
    let body_str = response.text();
    assert!(
        body_str.contains("No emails captured yet"),
        "inbox should show empty state: {body_str}"
    );
}

#[tokio::test]
async fn dev_inbox_not_mounted_when_smtp_configured() {
    let app = TestApp::new_with_mailer(failing_mailer()).await;

    let response = app.get("/_dev/mail").await;

    response.assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn dev_inbox_clear_empties_store() {
    let app = TestApp::new().await;
    app.login_admin().await;

    app.mailer.send(test_email("first")).await.expect("send 1");
    app.mailer.send(test_email("second")).await.expect("send 2");

    let response = app.get("/_dev/mail").await;
    response.assert_status_ok();
    let body_str = response.text();
    assert!(
        body_str.contains("first"),
        "should show first email: {body_str}"
    );
    assert!(
        body_str.contains("second"),
        "should show second email: {body_str}"
    );

    let response = app.post("/_dev/mail", "").await;
    assert!(response.status_code().is_redirection(), "expected redirect");

    let response = app.get("/_dev/mail").await;
    response.assert_status_ok();
    let body_str = response.text();
    assert!(
        body_str.contains("No emails captured yet"),
        "inbox should be empty after clear: {body_str}"
    );
}

#[tokio::test]
async fn dev_inbox_lists_newest_first_and_links_to_the_listed_message() {
    let app = TestApp::new().await;
    app.login_admin().await;
    app.mailer
        .send(test_email("older message"))
        .await
        .expect("send older");
    app.mailer
        .send(test_email("newer message"))
        .await
        .expect("send newer");

    let inbox = app.get("/_dev/mail").await.text();
    let rows: Vec<&str> = inbox.split("href=\"/_dev/mail/").skip(1).collect();
    assert_eq!(rows.len(), 2, "{inbox}");

    for (row, subject) in rows.into_iter().zip(["newer message", "older message"]) {
        assert!(row.contains(subject), "expected {subject} in row: {row}");

        let (idx, _) = row.split_once('"').expect("closing quote of the link");
        let response = app.get(&format!("/_dev/mail/{idx}")).await;
        response.assert_status_ok();
        let detail = response.text();
        assert!(
            detail.contains(subject),
            "the link for {subject} opened another message: {detail}"
        );
    }
}

#[tokio::test]
async fn dev_inbox_detail_escapes_email_html_in_srcdoc() {
    let app = TestApp::new().await;
    app.login_admin().await;

    app.mailer
        .send(OutgoingEmail {
            from: "test@example.com".to_string(),
            to: "user@example.com".to_string(),
            subject: "xss probe".to_string(),
            html: r#"<script>alert("xss")</script>"#.to_string(),
            text: "plain".to_string(),
        })
        .await
        .expect("send");

    let response = app.get("/_dev/mail/0").await;

    response.assert_status_ok();
    let body_str = response.text();

    // HTML-escaped inside srcdoc — raw angle brackets must never appear.
    let numeric = body_str.contains("&#60;script&#62;");
    let named = body_str.contains("&lt;script&gt;");
    assert!(
        numeric || named,
        "email HTML should be escaped in srcdoc: {body_str}"
    );
    assert!(
        !body_str.contains("<script>"),
        "raw <script> must never reach the response: {body_str}"
    );
}

#[tokio::test]
async fn dev_inbox_detail_returns_404_for_missing_index() {
    let app = TestApp::new().await;
    app.login_admin().await;

    let response = app.get("/_dev/mail/999").await;

    response.assert_status(StatusCode::NOT_FOUND);
}

/// htmx: Clear All answers with HX-Redirect instead of a 3xx.
#[tokio::test]
async fn dev_inbox_clear_htmx_returns_hx_redirect() {
    let app = TestApp::new().await;
    app.login_admin().await;
    app.mailer.send(test_email("first")).await.expect("send");

    let response = app.post_htmx("/_dev/mail", "").await;

    response.assert_status_ok();
    assert_eq!(
        response.header("hx-redirect"),
        "/_dev/mail",
        "htmx clear should HX-Redirect to the inbox"
    );
}

/// A stranger requests a reset for the admin and must not be able to read the
/// link from the capture mailbox.
#[tokio::test]
async fn anonymous_cannot_read_captured_reset_email() {
    let app = TestApp::new().await;
    let admin = factories::user(
        &app.pool,
        UserOptions {
            is_admin: true,
            ..Default::default()
        },
    )
    .await;

    app.post(
        "/forgot-password",
        &form_body(&[("email", &admin.user.email)]),
    )
    .await;
    let emails = wait_for_mail(&app.mailer).await;
    assert_eq!(emails.len(), 1, "reset email should be captured");

    for uri in ["/_dev/mail", "/_dev/mail/0"] {
        let body = app.get(uri).await.text();
        assert!(
            !body.contains(&emails[0].subject) && !body.contains("reset-password?token="),
            "anonymous client read the reset email at {uri}: {body}"
        );
    }
}

/// GET index, GET detail and POST clear: every mailbox route.
async fn mailbox_responses(app: &TestApp) -> [TestResponse; 3] {
    [
        app.get("/_dev/mail").await,
        app.get("/_dev/mail/0").await,
        app.post("/_dev/mail", "").await,
    ]
}

/// Anonymous visitors are sent to log in and non-admins are refused, on every
/// mailbox route, and neither sees nor clears captured mail.
#[tokio::test]
async fn inbox_requires_admin() {
    let app = TestApp::new().await;
    app.mailer
        .send(test_email("secret subject"))
        .await
        .expect("send");

    for response in mailbox_responses(&app).await {
        assert!(
            response
                .maybe_header("location")
                .is_some_and(|l| l.to_str().unwrap().starts_with("/login")),
            "anonymous should be sent to /login, got {}",
            response.status_code()
        );
        assert!(!response.text().contains("secret subject"));
    }

    let member = factories::user(&app.pool, UserOptions::default()).await;
    app.login_as(&member.user).await;
    for response in mailbox_responses(&app).await {
        response.assert_status(StatusCode::FORBIDDEN);
        assert!(!response.text().contains("secret subject"));
    }

    assert_eq!(
        app.mailer.all().len(),
        1,
        "mail must survive refused clears"
    );
}
