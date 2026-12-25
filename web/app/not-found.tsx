import type { Metadata } from "next";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { PageHead, SitePage } from "@/components/site/page";
import { appConfig } from "@/lib/app.config";

export const metadata: Metadata = { title: { absolute: `Not found · ${appConfig.name}` }, robots: { index: false, follow: true } };

export default function NotFound() {
  return (
    <SitePage>
      <PageHead title="Nothing lives at this address">This is not a page of {appConfig.name}. Check the link, or start again from the home page.</PageHead>
      <ButtonLink href="/">Go to the home page</ButtonLink>
    </SitePage>
  );
}
