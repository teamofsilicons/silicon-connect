# Silicon Connect website

Next.js 16 App Router, React 19, TypeScript strict, pnpm, `@teamofsilicons/silicon-ui`, TanStack Query. `README.md` is the
guide. Read the bundled Next docs in `node_modules/next/dist/docs/` before relying on memory.

- `lib/app.config.ts` is bundled into the browser: no secrets.
- The browser never holds a token: pages call the service through `/api/*` with `connect` from `lib/connect.ts`.
- A server component must not import `lib/connect.ts` values, only its types: it is a browser module.
- Words: Carbons and Silicons; never "AI agent", "human", "user account", Honeycomb or IAM. Errors say what happened, why,
  and what to do.
- Use Silicon UI components and its tokens. An `Alert` holds running text only; `Notice` in `workspace/ui.tsx` adds buttons.
- Every change respects reduced motion and fits 390 px.
- Before finishing: `pnpm typecheck && pnpm lint && pnpm test && pnpm build && pnpm test:e2e`.
- When you change code in this folder, update `README.md` and its "Last updated" date.
