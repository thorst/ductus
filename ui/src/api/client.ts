// The REST API, typed from its OpenAPI document (schema.d.ts is generated: `npm run api-types`
// after `ductus api-spec > openapi.json`). The UI uses only this public API.
//
// The browser is signed in by a session cookie the engine set (scripts can't read it). Every
// request carries `X-Ductus: 1`, which the engine requires for changes made with the cookie:
// other sites can't send it, so they can't act through someone's session. It says `idle` instead
// of `1` when nobody has touched the page for a minute: the screens refresh by themselves, and that
// mustn't keep a session from ending unused (`auth.session.idle`).

import createClient, { type Middleware } from "openapi-fetch";
import type { components, paths } from "./schema";

export type Schemas = components["schemas"];

export const api = createClient<paths>({ baseUrl: "/api/v1", credentials: "same-origin" });

/** An answer that isn't 2xx: the engine's own words (`{"error": "..."}`) and the status. */
export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

/** Set by the app: what to do when the session has ended (go to the sign-in page). */
export const auth = { onSignedOut: () => {} };

const IDLE_AFTER_MS = 60_000;
let touched = Date.now();
for (const event of ["pointerdown", "pointermove", "keydown", "wheel", "touchstart"])
  window.addEventListener(event, () => (touched = Date.now()), { capture: true, passive: true });

/** `X-Ductus` for a request made now: `1` with someone at the screen, `idle` without. */
export const presence = () => (Date.now() - touched < IDLE_AFTER_MS ? "1" : "idle");

const middleware: Middleware = {
  onRequest({ request }) {
    request.headers.set("X-Ductus", presence());
    return request;
  },
  onResponse({ response, request }) {
    if (response.status === 401 && !new URL(request.url).pathname.endsWith("/session")) auth.onSignedOut();
    return response;
  },
};
api.use(middleware);

/**
 * A call to an operation the generated types don't know: a build's own (`src/extensions`), whose
 * pages declare what it answers. The same session, headers and sign-out as `api`'s calls.
 */
export async function request<T>(method: "GET" | "PUT" | "POST" | "DELETE", path: string, body?: unknown): Promise<T> {
  type Call = (path: string, init: object) => Promise<{ data?: T; error?: unknown; response: Response }>;
  const call = (api as unknown as Record<typeof method, Call>)[method];
  return unwrap(await call(path, body === undefined ? {} : { body }));
}

/** The data of an openapi-fetch result, or its error thrown as an `ApiError`. */
export function unwrap<T>(result: { data?: T; error?: unknown; response: Response }): T {
  if (result.response.ok && result.data !== undefined) return result.data;
  const error = result.error as { error?: string } | undefined;
  throw new ApiError(result.response.status, error?.error ?? `${result.response.status} ${result.response.statusText}`);
}
