//! What an API token can do. Each route says which right it needs, in [`access`]: one that
//! says nothing refuses all tokens.

use axum::http::Method;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Chosen one by one when a token is created.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Right {
    /// Records, covers and search.
    Catalogue,
    Download,
    /// Whole files too, even if the owner cannot download them.
    ReadOnline,
    /// Books and files.
    Add,
    /// Records.
    Edit,
    /// Move books to the trash, and restore them.
    Trash,
    /// For good.
    Delete,
    /// Reading positions, statuses, notes and ratings.
    Personal,
}

impl Right {
    pub const ALL: [Self; 8] = [
        Self::Catalogue,
        Self::Download,
        Self::ReadOnline,
        Self::Add,
        Self::Edit,
        Self::Trash,
        Self::Delete,
        Self::Personal,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Catalogue => "catalogue",
            Self::Download => "download",
            Self::ReadOnline => "read_online",
            Self::Add => "add",
            Self::Edit => "edit",
            Self::Trash => "trash",
            Self::Delete => "delete",
            Self::Personal => "personal",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|right| right.name() == name)
    }
}

/// Said to a token that has no such right, and that cannot have it any more: these tokens
/// were made when there was no choice.
pub const FULL_ACCESS: &str = "full_access";

/// Who a route is for, besides people who signed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Asks nothing of anyone, or something else than a session or a token.
    Open,
    /// Any token: the route checks its rights itself.
    Any,
    /// Tokens with this right.
    With(Right),
    /// Tokens with full access only.
    Full,
    /// No token at all.
    Person,
}

/// The part of the path of a route that tells what it does, whether it is of the interface or
/// of a version of the API for programs.
pub fn below_api(path: &str) -> &str {
    let path = path.strip_prefix("/api").unwrap_or(path);
    path.strip_prefix("/v1").unwrap_or(path)
}

/// Who a route below `/api` is for.
pub fn access(method: &Method, path: &str) -> Option<Access> {
    use Access::{Any, Full, Open, Person, With};
    use Right::{Add, Catalogue, Delete, Download, Edit, Personal, ReadOnline, Trash};
    // The same answer, without its content.
    let method = match *method {
        Method::HEAD => "GET",
        _ => method.as_str(),
    };
    Some(match (method, path) {
        ("GET", "/health" | "/openapi.json" | "/docs")
        | ("GET", "/auth/registration" | "/auth/invitations/:token" | "/exports/:ticket")
        | ("GET", "/auth/password-links/:token")
        | (
            "POST",
            "/auth/login" | "/auth/logout" | "/auth/register" | "/auth/accept-invitation"
            | "/auth/password",
        )
        // Whoever has a link has what its token can do with this file.
        | ("GET" | "POST", "/links/:ticket")
        // An assistant brings its code or its refresh token.
        | ("POST", "/oauth/token") => Open,

        ("POST", "/mcp") => Any,

        (_, "/tokens" | "/tokens/:id")
        | (_, "/auth/totp" | "/auth/totp/:action")
        | ("GET", "/admin/users/:id/deletion")
        | ("POST" | "PATCH" | "PUT" | "DELETE", "/admin/users" | "/admin/users/:id")
        | ("POST", "/admin/invitations" | "/admin/users/:id/password-link")
        | ("DELETE", "/admin/invitations/:id")
        | ("POST", "/me/password" | "/me/sessions/end")
        | ("PUT", "/admin/settings/registration" | "/admin/settings/ai")
        | ("PUT", "/admin/settings/sources" | "/admin/settings/absent" | "/admin/settings/smtp")
        | ("PUT", "/admin/settings/mcp")
        | ("POST", "/admin/settings/modules" | "/admin/settings/modules/test")
        | ("PATCH" | "DELETE", "/admin/settings/modules/:id")
        | (_, "/me/hidden" | "/me/hidden/show" | "/me/hidden/hide" | "/me/hidden/open")
        | (_, "/libraries/:id/hidden")
        | ("POST", "/oauth/request" | "/oauth/decision")
        | ("POST", "/libraries/:id/members")
        | ("DELETE", "/libraries/:id/members/:user_id") => Person,
        (_, path) if path.starts_with("/auth/totp/") => Person,

        ("GET", "/libraries" | "/languages" | "/source-modules")
        | ("GET" | "POST", "/libraries/:id/books/ids")
        | ("GET", "/books" | "/libraries/:id/books" | "/books/:id" | "/books/:id/cover")
        | ("GET", "/books/:id/contents" | "/books/:id/similar")
        | ("GET", "/search" | "/libraries/:id/search")
        | ("GET", "/suggestions" | "/libraries/:id/suggestions")
        | ("GET", "/publications" | "/libraries/:id/publications")
        | ("GET", "/periods" | "/libraries/:id/periods")
        | ("GET", "/opds" | "/opds/libraries/:id" | "/changes") => With(Catalogue),

        ("GET", "/books/:id/formats/:format")
        | ("GET" | "POST", "/books/:id/formats/:format/text") => With(Download),

        ("GET", "/books/:id/formats/:format/read")
        | (
            "GET",
            "/books/:id/formats/:format/pages" | "/books/:id/formats/:format/pages/:page",
        ) => With(ReadOnline),

        // Replacing a file needs the right to edit too.
        ("POST", "/libraries/:id/books" | "/books/:id/formats") => With(Add),

        // Moving a book needs the right to add too.
        ("PATCH", "/books" | "/books/:id")
        | ("POST", "/books/:id/move" | "/libraries/:id/books/move")
        | ("GET", "/moves/:id" | "/edits/:id")
        | ("POST", "/libraries/:id/books/shared" | "/libraries/:id/books/edit" | "/edits/:id/undo")
        | ("PUT", "/books/:id/articles" | "/books/:id/cover" | "/libraries/:id/books/type")
        | ("POST", "/books/:id/cover/previous" | "/books/:id/completion/undo")
        | ("GET", "/books/:id/covers")
        | ("POST", "/books/:id/covers/address")
        | ("POST", "/books/:id/confirm" | "/libraries/:id/books/confirm")
        | ("GET" | "POST" | "DELETE", "/books/:id/proposals")
        | ("GET", "/books/:id/proposals/covers/:source/:cover") => With(Edit),

        ("GET", "/libraries/:id/trash")
        | ("POST", "/books/trash" | "/books/:id/trash" | "/books/:id/restore")
        | ("POST", "/libraries/:id/books/trash" | "/libraries/:id/books/restore") => With(Trash),
        ("DELETE", "/books/:id" | "/books/:id/formats/:format") => With(Delete),

        (_, "/books/:id/position" | "/books/:id/status" | "/books/:id/reader-settings")
        | (_, "/books/:id/annotations" | "/annotations/:id")
        | (_, "/books/:id/appreciation" | "/books/:id/appreciations") => With(Personal),

        // The account and the settings of the interface.
        (_, "/me" | "/me/export" | "/me/display" | "/views" | "/views/:id")
        | (_, "/catalogues" | "/catalogues/:id")
        // These take all the libraries of the person into account.
        | (_, "/recommendations" | "/recommendations/absent" | "/books/:id/dismissal")
        | (_, "/recommendations/absent/:source/:id/dismissal")
        | ("GET", "/recommendations/covers/:source/:cover")
        // The management of a library, and of the server.
        | ("POST", "/libraries")
        | ("GET", "/libraries/:id/members" | "/libraries/:id/audit" | "/libraries/:id/review")
        | (_, "/libraries/:id/index" | "/imports")
        | (_, "/libraries/:id/import" | "/libraries/:id/import/resume")
        | (_, "/libraries/:id/import/stop" | "/libraries/:id/import/nextcloud")
        | (_, "/libraries/:id/import/nextcloud/:ticket")
        | (_, "/libraries/:id/export" | "/libraries/:id/export/:ticket")
        | (_, "/libraries/:id/cleaning" | "/libraries/:id/cleaning/stop")
        | (_, "/libraries/:id/cleaning/log" | "/libraries/:id/completion")
        | (_, "/libraries/:id/completion/stop" | "/libraries/:id/completion/undo")
        | (_, "/libraries/:id/scans" | "/libraries/:id/scans/stop")
        | (_, "/libraries/:id/batches" | "/libraries/:id/batches/estimate")
        | (_, "/batches/:id" | "/batches/:id/stop" | "/batches/:id/retry")
        | (_, "/libraries/:id/names/duplicates" | "/libraries/:id/names/merge")
        | (_, "/libraries/:id/names/distinct")
        | ("GET", "/admin/users" | "/admin/audit" | "/admin/settings" | "/admin/settings/ai")
        | ("GET", "/admin/settings/sources" | "/admin/settings/absent" | "/admin/settings/smtp")
        | ("GET", "/admin/settings/mcp" | "/admin/settings/modules" | "/admin/invitations") => {
            Full
        }
        _ => return None,
    })
}

/// The token of a request.
#[derive(Clone, Debug)]
pub struct Limits {
    pub token: Uuid,
    /// The name that its owner gave it.
    pub name: String,
    /// Null for full access.
    pub rights: Option<Vec<Right>>,
    /// Null for all those of the owner.
    pub libraries: Option<Vec<Uuid>>,
}

impl Limits {
    /// The name of the right that is missing for a route, if any.
    pub fn missing(&self, access: Option<Access>) -> Option<&'static str> {
        match (access, &self.rights) {
            (Some(Access::With(right)), Some(rights)) if !rights.contains(&right) => {
                Some(right.name())
            }
            (Some(Access::Full) | None, Some(_)) => Some(FULL_ACCESS),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_route_says_who_can_use_it() {
        let internal = crate::routes::openapi::spec();
        let contract = crate::routes::v1::spec::spec();
        let mut with = Vec::new();
        let paths = [&internal, &contract].map(|spec| spec["paths"].as_object().unwrap());
        for (path, operations) in paths.into_iter().flatten() {
            let path = path.replace('{', ":").replace('}', "");
            for method in operations.as_object().unwrap().keys() {
                let method = method.to_uppercase();
                let found = access(&method.parse().unwrap(), &path);
                assert!(found.is_some(), "{method} {path}");
                if let Some(Access::With(right)) = found {
                    with.push(right);
                }
            }
        }
        with.sort();
        with.dedup();
        assert_eq!(with, Right::ALL);
        assert_eq!(access(&Method::GET, "/new"), None);
        assert_eq!(access(&Method::HEAD, "/new"), None);
        let cover = Some(Access::With(Right::Catalogue));
        assert_eq!(access(&Method::HEAD, "/books/:id/cover"), cover);
        let trash = "/books/:id/trash";
        assert_eq!(access(&Method::HEAD, trash), access(&Method::GET, trash));
    }

    #[test]
    fn a_route_that_says_nothing_refuses_limited_tokens() {
        let every = Limits {
            token: Uuid::nil(),
            name: String::new(),
            rights: Some(Right::ALL.to_vec()),
            libraries: None,
        };
        assert_eq!(every.missing(None), Some(FULL_ACCESS));
        assert_eq!(every.missing(Some(Access::With(Right::Delete))), None);
        for right in Right::ALL {
            assert_eq!(Right::from_name(right.name()), Some(right));
        }
    }
}
