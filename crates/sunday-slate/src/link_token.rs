use std::fmt;
use std::str::FromStr;

/// The token in a password-reset or invite link: `"{id}.{secret}"`. The id is
/// a row in that link's own table, which stores a hash of the secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkToken {
    pub id: i64,
    pub secret: String,
}

impl fmt::Display for LinkToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.id, self.secret)
    }
}

impl FromStr for LinkToken {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (id, secret) = s.split_once('.').ok_or(())?;
        let id: i64 = id.parse().map_err(|_| ())?;
        if secret.is_empty() {
            return Err(());
        }
        Ok(LinkToken {
            id,
            secret: secret.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_already_sent_keep_their_format() {
        let token = LinkToken {
            id: 42,
            secret: "3f9a-c1".to_string(),
        };
        assert_eq!(token.to_string(), "42.3f9a-c1");
        assert_eq!("42.3f9a-c1".parse(), Ok(token));
    }

    #[test]
    fn parse_rejects_missing_dot() {
        assert!("nodothere".parse::<LinkToken>().is_err());
    }

    #[test]
    fn parse_rejects_non_numeric_id() {
        assert!("abc.secret".parse::<LinkToken>().is_err());
    }

    #[test]
    fn parse_rejects_empty_secret() {
        assert!("42.".parse::<LinkToken>().is_err());
    }
}
