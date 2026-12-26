//! Every teamofsilicons.com address Silicon Connect calls or links to. Nothing else in the
//! code spells one out. Pages are on `<app>.teamofsilicons.com`, backends on
//! `backend.<app>.teamofsilicons.com`. Each one is only a default: settings come first.

/// Silicon Connect's website.
pub const CONNECT: &str = "https://connect.teamofsilicons.com";
/// Silicon Connect's service.
pub const CONNECT_BACKEND: &str = "https://backend.connect.teamofsilicons.com";

/// Silicon Accounts' pages, and the issuer in its tokens. The issuer is a name, not an
/// address to call: never build it from the backend address.
pub const ACCOUNTS: &str = "https://accounts.teamofsilicons.com";
pub const ACCOUNTS_BACKEND: &str = "https://backend.accounts.teamofsilicons.com";

/// The Silicon Apps store's pages.
pub const APPS: &str = "https://apps.teamofsilicons.com";
pub const CONTACTS_BACKEND: &str = "https://backend.contacts.teamofsilicons.com";
pub const ORGANIZATIONS_BACKEND: &str = "https://backend.organizations.teamofsilicons.com";
/// Silicon Ting's pages.
pub const TING: &str = "https://ting.teamofsilicons.com";
pub const TING_BACKEND: &str = "https://backend.ting.teamofsilicons.com";

/// What the service was called when 0.2.0 and earlier saved a computer's hosts, with their
/// tokens and provider credentials. Nothing calls it. It only finds those files again.
pub const SAVED_CONNECT_BACKEND: &str = "https://api.connect.teamofsilicons.com";

/// The name that a backend's saved hosts are kept under.
pub fn saved_as(backend: &str) -> &str {
    if backend == CONNECT_BACKEND {
        SAVED_CONNECT_BACKEND
    } else {
        backend
    }
}
