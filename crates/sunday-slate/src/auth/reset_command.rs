use std::io;

use anyhow::{Context, bail, ensure};
use garde::Validate;
use sqlx::{Connection, SqliteConnection};

use super::password::{self, Password};
use super::store;
use crate::users::store as users;

pub async fn run(
    database_url: &str,
    email: &str,
    mut read_password: impl FnMut(&'static str) -> io::Result<String>,
) -> anyhow::Result<()> {
    // Not `Db::open`, which creates a missing database and runs migrations.
    let mut conn = SqliteConnection::connect(database_url)
        .await
        .with_context(|| format!("opening {database_url}"))?;
    let Some(user) = users::find_by_email(&mut conn, email).await? else {
        bail!("no user has the email address {email}");
    };

    let mut read = |prompt| {
        read_password(prompt)
            .context("reading the password needs a terminal (with docker exec, use -it)")
    };
    let new_password = Password(read("New password: ")?);
    new_password.validate().context("invalid password")?;
    ensure!(
        read("Repeat the new password: ")? == new_password.0,
        "the passwords do not match"
    );

    let hash = password::hash(&new_password.0);
    // Sessions are tied to the hash, so changing it also ends them.
    let mut tx = conn.begin().await?;
    users::update_password_hash(&mut *tx, user.id, &hash).await?;
    store::mark_token_used(&mut *tx, user.id).await?;
    tx.commit().await?;
    println!("Password reset for {}.", user.email);
    Ok(())
}

#[cfg(test)]
mod tests {
    use sqlx::SqlitePool;

    use super::*;
    use crate::tests::factories::{ResetTokenOptions, UserOptions};
    use crate::tests::utils::form_body;
    use crate::tests::{TestApp, factories};

    fn file_url(pool: &SqlitePool) -> String {
        format!(
            "sqlite://{}",
            pool.connect_options().get_filename().display()
        )
    }

    async fn can_sign_in(app: &TestApp, email: &str, password: &str) -> bool {
        app.post(
            "/login",
            &form_body(&[("email", email), ("password", password)]),
        )
        .await
        .status_code()
        .is_redirection()
    }

    #[sqlx::test]
    async fn resets_the_password_while_the_server_runs(pool: SqlitePool) {
        let url = file_url(&pool);
        let app = TestApp::from_pool(pool).await;
        let admin = app.login_admin().await;
        let email = &admin.user.email;
        app.get("/admin").await.assert_status_ok();
        let emailed = factories::reset_token(
            &app.pool,
            ResetTokenOptions {
                user: Some(admin.user.clone()),
            },
        )
        .await;

        run(&url, &email.to_uppercase(), |_| Ok("newpass123".to_owned()))
            .await
            .unwrap();

        let after = app.get("/admin").await;
        assert!(
            after.status_code().is_redirection(),
            "the old session must end, got {}",
            after.status_code()
        );
        let link = app
            .get(&format!("/reset-password?token={}", emailed.token()))
            .await;
        assert_eq!(link.header("location"), "/forgot-password");
        assert!(!can_sign_in(&app, email, &admin.password).await);
        assert!(can_sign_in(&app, email, "newpass123").await);
    }

    #[sqlx::test]
    async fn an_unknown_user_fails_before_asking_for_a_password(pool: SqlitePool) {
        let error = run(&file_url(&pool), "nobody@example.com", |_| {
            panic!("asked for a password")
        })
        .await
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "no user has the email address nobody@example.com"
        );
    }

    #[tokio::test]
    async fn a_missing_database_fails_instead_of_being_created() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sunday-slate.db");
        let url = format!("sqlite://{}", file.display());
        let error = run(&url, "you@example.com", |_| panic!("asked for a password"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains(&url), "{error}");
        assert!(!file.exists());
    }

    #[sqlx::test]
    async fn rejected_passwords_leave_the_old_one_in_place(pool: SqlitePool) {
        let url = file_url(&pool);
        let app = TestApp::from_pool(pool).await;
        let user = factories::user(&app.pool, UserOptions::default()).await;
        for (first, second, expected) in [
            ("short", "short", "length is lower than 8"),
            ("newpass123", "newpass124", "do not match"),
        ] {
            let mut answers = [first, second].into_iter();
            let error = run(&url, &user.user.email, |_| {
                Ok(answers.next().unwrap().to_owned())
            })
            .await
            .unwrap_err();
            assert!(format!("{error:#}").contains(expected), "{error:#}");
        }
        assert!(can_sign_in(&app, &user.user.email, &user.password).await);
    }
}
