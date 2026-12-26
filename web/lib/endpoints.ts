/**
 * Every teamofsilicons.com address this site calls or links to. Nothing else in web/ spells one out. Pages are on
 * `<app>.teamofsilicons.com`, backends on `backend.<app>.teamofsilicons.com`. What the server calls can be set with
 * environment variables (lib/server/env.ts); these are the defaults. Bundled into the browser: no secrets.
 */
export const CONNECT_BACKEND = "https://backend.connect.teamofsilicons.com";

export const ACCOUNTS = "https://accounts.teamofsilicons.com";
export const ACCOUNTS_BACKEND = "https://backend.accounts.teamofsilicons.com";

export const APPS = "https://apps.teamofsilicons.com";
export const FAMILY = "https://teamofsilicons.com";
/** Where profile photos are. */
export const IRIS = "https://iris.teamofsilicons.com";
export const ORGANIZATIONS = "https://organizations.teamofsilicons.com";
export const TING = "https://ting.teamofsilicons.com";
