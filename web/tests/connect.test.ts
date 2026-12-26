/** What the workspace decides from a connection's provider account: whether its sign-in works, and who can sign in. */
import assert from "node:assert/strict";
import { test } from "node:test";
import { canSignIn, signInWorks, type ProviderAccount } from "../lib/connect";

const account = (overrides: Partial<ProviderAccount> = {}): ProviderAccount => ({ connected: true, account: null, label: "Ada", kind: "oauth", own_app: false, ...overrides });

test("a sign-in works while it is saved and nobody has to sign in again", () => {
  assert.equal(signInWorks(account({ sign_in_again: false })), true);
  assert.equal(signInWorks(account()), true, "a service that does not say it yet");
  assert.equal(signInWorks(account({ sign_in_again: true })), false, "saved, but it stopped working");
  assert.equal(signInWorks(account({ connected: false })), false);
  assert.equal(signInWorks(null), false);
});

test("only who signs in for a connection is asked to do it again", () => {
  assert.equal(canSignIn({ auth_mode: "shared", can_manage: true }), true);
  assert.equal(canSignIn({ auth_mode: "shared", can_manage: false }), false, "somebody who only uses it waits for its owner");
  assert.equal(canSignIn({ auth_mode: "per-user", can_manage: false }), true, "their own account");
  assert.equal(canSignIn({ auth_mode: "none", can_manage: true }), false);
});
