use std::path::PathBuf;

/// A string that must not appear in debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Reads the secret from the variable `name`, or from the file named by
    /// `{name}_FILE` (Docker secrets, systemd credentials). Empty means unset.
    pub fn from_vars(
        name: &str,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Self>, SecretError> {
        let file_var = format!("{name}_FILE");
        let value = var(name).filter(|value| !value.is_empty());
        let path = var(&file_var).filter(|path| !path.is_empty());
        let value = match (value, path) {
            (Some(_), Some(_)) => {
                return Err(SecretError::BothSet {
                    name: name.to_owned(),
                    file_var,
                });
            }
            (Some(value), None) => value,
            (None, Some(path)) => {
                let path = PathBuf::from(path);
                let contents =
                    std::fs::read_to_string(&path).map_err(|source| SecretError::Read {
                        file_var,
                        path,
                        source,
                    })?;
                trim_one_newline(contents)
            }
            (None, None) => return Ok(None),
        };
        Ok((!value.is_empty()).then_some(Self(value)))
    }
}

// Files written by `echo` or editors end in one newline that is not part of the secret.
fn trim_one_newline(mut value: String) -> String {
    if value.ends_with('\n') {
        value.pop();
        if value.ends_with('\r') {
            value.pop();
        }
    }
    value
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("{name} and {file_var} are both set; set only one")]
    BothSet { name: String, file_var: String },
    #[error("reading {file_var} ({}): {source}", path.display())]
    Read {
        file_var: String,
        path: PathBuf,
        source: std::io::Error,
    },
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Secret, SecretError};

    fn read(vars: &[(&str, &str)]) -> Result<Option<Secret>, SecretError> {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Secret::from_vars("APP_KEY", |name| vars.get(name).cloned())
    }

    #[test]
    fn debug_redacts_the_value() {
        let secret = Secret::new("sentinel");
        assert_eq!(secret.expose(), "sentinel");
        assert_eq!(format!("{secret:?}"), "[redacted]");
        assert_eq!(format!("{:?}", Some(&secret)), "Some([redacted])");
    }

    #[test]
    fn reads_the_variable_and_treats_empty_as_unset() {
        assert_eq!(
            read(&[("APP_KEY", "sentinel")]).unwrap().unwrap().expose(),
            "sentinel"
        );
        assert!(read(&[("APP_KEY", "")]).unwrap().is_none());
        assert!(read(&[]).unwrap().is_none());
    }

    #[test]
    fn file_variable_reads_the_file_and_trims_one_trailing_newline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        std::fs::write(&path, "sentinel\n\n").unwrap();
        let secret = read(&[("APP_KEY_FILE", path.to_str().unwrap())]).unwrap();
        assert_eq!(secret.unwrap().expose(), "sentinel\n");

        std::fs::write(&path, "sentinel\r\n").unwrap();
        let secret = read(&[("APP_KEY_FILE", path.to_str().unwrap())]).unwrap();
        assert_eq!(secret.unwrap().expose(), "sentinel");
    }

    #[test]
    fn setting_both_or_a_missing_file_is_an_error_that_hides_the_value() {
        let err = read(&[("APP_KEY", "sentinel"), ("APP_KEY_FILE", "/nonexistent")]).unwrap_err();
        assert!(matches!(err, SecretError::BothSet { .. }));
        assert!(!err.to_string().contains("sentinel"));

        let err = read(&[("APP_KEY_FILE", "/nonexistent/key")]).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("reading APP_KEY_FILE (/nonexistent/key)")
        );
    }
}
