"use client";
/** What a call returned: text, pictures, sound and files the browser can show safely, then the raw JSON. */
import { useEffect, useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { connect, type Asset } from "@/lib/connect";
import { safeLink } from "@/lib/format";
import { Box, Row, styles, useChange } from "./ui";

type Content = Record<string, unknown>;
const list = (value: unknown): Content[] => (Array.isArray(value) ? value.filter(item => item && typeof item === "object") : []);
const text = (value: unknown) => (typeof value === "string" ? value : "");
// Only types that cannot run script, from bytes we decoded ourselves.
const PICTURES = ["image/png", "image/jpeg", "image/webp", "image/gif"];
const SOUNDS = ["audio/mpeg", "audio/mp3", "audio/wav", "audio/ogg", "audio/flac", "audio/mp4"];

function Media({ content }: { content: Content }) {
  const mime = text(content.mimeType) || "application/octet-stream";
  const data = text(content.data) || text(content.blob);
  const url = useMemo(() => {
    try {
      return data && data.length < 24 * 1024 * 1024 ? URL.createObjectURL(new Blob([Uint8Array.from(atob(data), char => char.charCodeAt(0))], { type: mime })) : null;
    } catch {
      return null;
    }
  }, [data, mime]);
  useEffect(() => () => { if (url) URL.revokeObjectURL(url); }, [url]);
  if (!url) return <p className={styles.quiet}>A file ({mime}) that cannot be shown here. It is in the full answer below.</p>;
  return (
    <div className={styles.section}>
      {/* eslint-disable-next-line @next/next/no-img-element -- a blob, not an address */}
      {PICTURES.includes(mime) ? <img src={url} alt={text(content.name) || "Picture in the answer"} /> : SOUNDS.includes(mime) ? <audio controls src={url} preload="none" /> : null}
      <p><a href={url} download={text(content.name) || "result"}>Download ({mime})</a></p>
    </div>
  );
}

function Block({ content }: { content: Content }) {
  if (content.type === "text") return <pre className={styles.pre} tabIndex={0}>{text(content.text)}</pre>;
  if (content.type === "image" || content.type === "audio") return <Media content={content} />;
  if (content.type === "resource_link") {
    const href = safeLink(text(content.uri));
    return <p>{href ? <a href={href} target="_blank" rel="noopener noreferrer nofollow">{text(content.title) || text(content.name) || href}</a> : <code>{text(content.uri)}</code>}</p>;
  }
  const resource = content.type === "resource" && content.resource && typeof content.resource === "object" ? (content.resource as Content) : null;
  if (resource) return typeof resource.blob === "string" ? <Media content={resource} /> : <pre className={styles.pre} tabIndex={0}>{text(resource.text)}</pre>;
  return <pre className={styles.pre} tabIndex={0}>{JSON.stringify(content, null, 2)}</pre>;
}

function Files({ callId }: { callId: string }) {
  const files = useQuery({ queryKey: ["assets", callId], queryFn: () => connect.assets(callId) });
  const save = useChange((file: Asset) => connect.assetLink(callId, file.index), url => window.location.assign(url));
  // The service also offers the text above as files.
  const shown = files.data?.filter(file => !/^(result-\d+\.txt|structured-output\.json)$/.test(file.name)) ?? [];
  if (shown.length === 0) return null;
  return <Box>{shown.map(file => <Row key={file.index} title={file.name} note={`${file.mime_type}, ${Math.max(1, Math.round(file.size / 1024))} KB`} end={<Button size="xs" variant="soft" loading={save.isPending && save.variables.index === file.index} onClick={() => save.mutate(file)}>Download</Button>} />)}</Box>;
}

export function McpResult({ result, callId }: { result: unknown; callId?: string }) {
  const data = (result && typeof result === "object" ? result : { value: result }) as Content;
  const blocks = [...list(data.content), ...list(data.contents).map(resource => ({ type: "resource", resource }))];
  return (
    <div className={styles.result}>
      {data.isError === true && <Alert tone="danger" title="The tool answered with an error" />}
      {blocks.map((content, index) => <Block key={index} content={content} />)}
      {callId && <Files callId={callId} />}
      <details open={blocks.length === 0}><summary className={styles.quiet}>Full answer</summary><pre className={styles.pre} tabIndex={0}>{JSON.stringify(result, null, 2)}</pre></details>
    </div>
  );
}
