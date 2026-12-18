import type { Scenario } from "./scenario.mjs";
import type { TranscriptSummary } from "./transcript.mjs";

export type * from "./scenario.mjs";
export type * from "./transcript.mjs";

/** Options for {@link startMockdog}. */
export interface StartOptions {
  /** Path of the mockdog binary. Default: `MOCKDOG_BINARY`, else the `@mockdog/<platform>` package. */
  binary?: string;
  /** Address to listen on. Default: `127.0.0.1`. */
  host?: string;
}

/** Body of `GET /__mockdog/verify`. */
export interface VerifyResult {
  /** True when `problems` is empty. */
  ok: boolean;
  /** Every reason why the scenario fails so far. */
  problems: string[];
  total_turns_defined: number;
  main_turns_consumed: number;
  side_requests_handled: number;
  unexpected_requests: number;
}

/**
 * A server that {@link startMockdog} started. Call {@link MockdogServer.stop}, or declare it with
 * `await using`.
 * If the test process exits first, the server stops too.
 */
export interface MockdogServer extends AsyncDisposable {
  /** `http://host:port` for the base URL setting of the CLI. */
  readonly baseUrl: string;
  readonly host: string;
  readonly port: number;
  /** The result of `GET /__mockdog/verify`. */
  verify(): Promise<VerifyResult>;
  /** Every reason why the scenario fails so far. An empty list means it passed. */
  problems(): Promise<string[]>;
  /** Names, counts and lengths for every request so far. It never holds request text. */
  transcript(): Promise<TranscriptSummary>;
  /** Stops the server and removes the temporary scenario file. Safe to call twice. */
  stop(): Promise<void>;
}

/**
 * Starts mockdog for `scenario` on a free port and resolves when it accepts requests.
 *
 * @param scenario A scenario object, or the path of a `.toml` or `.json` scenario file.
 * @throws When the scenario is invalid (the message lists every error) or the binary is
 *   missing.
 */
export function startMockdog(scenario: Scenario | string, options?: StartOptions): Promise<MockdogServer>;
