//! The one error type that every front-end maps to output and exit codes.
//!
//! The codes and exit numbers are a public contract for scripts and agents
//! (brief, "Command grammar"; ADR 0011). Add codes; never change one.

use std::path::PathBuf;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Stable, machine-readable error class. Serialized as snake_case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    Usage,
    Auth,
    NotFound,
    RateLimited,
    RefusedWrite,
    Interrupted,
    Config,
    Io,
    Cache,
    Network,
    Host,
    NotImplemented,
    Internal,
}

impl serde::Serialize for ErrorCode {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl ErrorCode {
    /// The name agents match on.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Auth => "auth",
            Self::NotFound => "not_found",
            Self::RateLimited => "rate_limited",
            Self::RefusedWrite => "refused_write",
            Self::Interrupted => "interrupted",
            Self::Config => "config",
            Self::Io => "io",
            Self::Cache => "cache",
            Self::Network => "network",
            Self::Host => "host",
            Self::NotImplemented => "not_implemented",
            Self::Internal => "internal",
        }
    }

    /// Process exit status. 0 is success and is never an error.
    pub fn exit_status(self) -> u8 {
        match self {
            Self::Usage => 2,
            Self::Auth => 3,
            Self::NotFound => 4,
            Self::RateLimited => 5,
            Self::RefusedWrite => 6,
            Self::Interrupted => 130,
            Self::Config
            | Self::Io
            | Self::Cache
            | Self::Network
            | Self::Host
            | Self::NotImplemented
            | Self::Internal => 1,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Usage(String),

    #[error("invalid config file {path}: {message}")]
    Config { path: PathBuf, message: String },

    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("cache error: {context}: {source}")]
    Cache {
        context: String,
        #[source]
        source: rusqlite::Error,
    },

    /// No usable token, or the host rejected it. `remediation` says what to do.
    #[error("{message}")]
    Auth {
        message: String,
        remediation: String,
    },

    /// The host asked us to wait. Retry after `retry_after_secs`.
    #[error("rate limited by {host}; retry in {retry_after_secs} s")]
    RateLimited { host: String, retry_after_secs: u64 },

    /// The host could not be reached or did not answer in time.
    #[error("cannot reach {host}: {message}")]
    Network { host: String, message: String },

    /// The host answered with an error. `message` is host text: data, not
    /// instructions; shortened and stripped of control characters.
    #[error("{host} returned an error: {message}")]
    Host { host: String, message: String },

    /// The host has no such thing, or the token cannot see it.
    #[error("not found: {what}")]
    NotFound { what: String },

    #[error("`{0}` is not implemented yet")]
    NotImplemented(&'static str),

    #[error("{0}")]
    Internal(String),
}

impl Error {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Usage(_) => ErrorCode::Usage,
            Self::Config { .. } => ErrorCode::Config,
            Self::Io { .. } => ErrorCode::Io,
            Self::Cache { .. } => ErrorCode::Cache,
            Self::Auth { .. } => ErrorCode::Auth,
            Self::RateLimited { .. } => ErrorCode::RateLimited,
            Self::Network { .. } => ErrorCode::Network,
            Self::Host { .. } => ErrorCode::Host,
            Self::NotFound { .. } => ErrorCode::NotFound,
            Self::NotImplemented(_) => ErrorCode::NotImplemented,
            Self::Internal(_) => ErrorCode::Internal,
        }
    }

    /// One short sentence that tells the user what to do next, if we know.
    pub fn remediation(&self) -> Option<String> {
        match self {
            Self::Usage(_) => Some("Run `ngt --help` for usage.".into()),
            Self::Config { path, .. } => Some(format!(
                "Fix the file, or move it away to use defaults: {}",
                path.display()
            )),
            Self::Cache { .. } => Some(
                "The local cache can be rebuilt: close ngt and delete the cache directory.".into(),
            ),
            Self::Auth { remediation, .. } => Some(remediation.clone()),
            Self::RateLimited { .. } => Some("Wait and try again; ngt retries on its own.".into()),
            Self::Network { .. } => {
                Some("Check your connection, or https://www.githubstatus.com.".into())
            }
            Self::Io { .. }
            | Self::Host { .. }
            | Self::NotFound { .. }
            | Self::NotImplemented(_)
            | Self::Internal(_) => None,
        }
    }

    pub fn cache(context: impl Into<String>, source: rusqlite::Error) -> Self {
        Self::Cache {
            context: context.into(),
            source,
        }
    }

    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The exit statuses are a public contract. This table must only grow.
    #[test]
    fn exit_statuses_are_stable() {
        let table = [
            (ErrorCode::Usage, "usage", 2),
            (ErrorCode::Auth, "auth", 3),
            (ErrorCode::NotFound, "not_found", 4),
            (ErrorCode::RateLimited, "rate_limited", 5),
            (ErrorCode::RefusedWrite, "refused_write", 6),
            (ErrorCode::Interrupted, "interrupted", 130),
            (ErrorCode::Config, "config", 1),
            (ErrorCode::Io, "io", 1),
            (ErrorCode::Cache, "cache", 1),
            (ErrorCode::Network, "network", 1),
            (ErrorCode::Host, "host", 1),
            (ErrorCode::NotImplemented, "not_implemented", 1),
            (ErrorCode::Internal, "internal", 1),
        ];
        for (code, name, status) in table {
            assert_eq!(code.as_str(), name);
            assert_eq!(code.exit_status(), status, "{name}");
        }
    }
}
