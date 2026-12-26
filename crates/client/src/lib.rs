//! Primary Rust interface for Silicon Connect.
//!
//! [`Client`] is stateless: each request carries an explicit Silicon Accounts access
//! token for the `silicon-connect` app, and no sign-in, refresh or mutation retry is implicit.
//!
//! - `accounts` (default feature): sign in as Silicon Connect's public client: the device flow
//!   for Carbons, short-lived tokens for Silicons, refresh and sign-out.
//! - `session`: keep a sign-in in one explicit file with single-flight refresh.
//! - `local`: explicit host registries and the embedded host connector.
//!
//! ```no_run
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use silicon_connect_client::{Client, RequestContext};
//! use silicon_connect_client::accounts::{APP_ID, DEFAULT_ACCOUNTS_URL, SignIn};
//! // A Silicon: SLT from `silicon-accounts login --app silicon-connect -q`.
//! let slt = std::env::var("SLT")?;
//! let tokens = SignIn::new(DEFAULT_ACCOUNTS_URL, APP_ID)?.exchange_slt(&slt).await?;
//! let client = Client::new("https://backend.connect.teamofsilicons.com")?;
//! let context = RequestContext::authenticated(tokens.access_token.expose());
//! let connections = client.connections(&context).await?;
//! # Ok(()) }
//! ```
pub use silicon_connect_api::*;

#[cfg(feature = "accounts")]
pub mod accounts;
#[cfg(feature = "local")]
pub mod local;
#[cfg(feature = "session")]
pub mod session;
