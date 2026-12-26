/** Everything signed in: the session is checked here on the server, then the frame stays mounted between pages. */
import type { ReactNode } from "react";
import { Workspace } from "@/components/workspace/shell";
import { requireSession } from "@/lib/server/rsc";
import { accountsOrigin } from "@/lib/server/site";

export default async function WorkspaceLayout({ children }: { children: ReactNode }) {
  const { account, expiresAt } = await requireSession();
  return <Workspace key={account.uuid} session={{ signedIn: true, account, expiresAt }} accountsUrl={await accountsOrigin()}>{children}</Workspace>;
}
