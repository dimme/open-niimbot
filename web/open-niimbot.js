/**
 * Print labels from a website on the visitor's own Niimbot printer.
 *
 * The visitor runs the Open Niimbot agent (`open-niimbot serve`) and allows
 * this website once (`open-niimbot web allow https://your.site`).
 *
 *   import { OpenNiimbot } from "./open-niimbot.js";
 *   const printer = new OpenNiimbot();
 *   await printer.print({ template: "order", fields: { order_id: "10042" } });
 */

export const DEFAULT_URL = "http://127.0.0.1:17321";

/** `code` is stable, for use in programs. `message` is written for people. */
export class NiimbotError extends Error {
  constructor(code, message, job = null) {
    super(message);
    this.name = "NiimbotError";
    this.code = code;
    this.job = job;
  }
}

export class OpenNiimbot {
  constructor({ url = DEFAULT_URL, pollInterval = 300 } = {}) {
    this.url = url.replace(/\/+$/, "");
    this.pollInterval = pollInterval;
  }

  /** Printer state: "ready", "printing", "attention" or "unavailable". */
  async status() {
    return (await this.#json("/v1/status")).printer;
  }

  /** Saved templates with their size and field names. */
  async templates() {
    return (await this.#json("/v1/templates")).templates;
  }

  /** Render a label without printing. Resolves to a PNG Blob. */
  async preview(request) {
    return (await this.#send("/v1/preview", request)).blob();
  }

  /**
   * Print, and resolve once the labels are out of the printer.
   *
   * request: { template | label | image, fields | records, copies, density }
   * options: { onProgress(job), signal }. Aborting stops waiting, the labels
   * that were already sent still print.
   */
  async print(request, { onProgress, signal } = {}) {
    let job = await (await this.#send("/v1/print", request, signal)).json();
    let reported = "";
    for (;;) {
      const progress = `${job.state} ${job.done}`;
      if (progress !== reported) onProgress?.(job);
      reported = progress;
      if (job.state === "done") return job;
      if (job.state === "failed") throw new NiimbotError(job.error.code, job.error.message, job);
      await new Promise((resolve) => setTimeout(resolve, this.pollInterval));
      signal?.throwIfAborted();
      try {
        job = await this.#json(`/v1/jobs/${job.id}`, signal);
      } catch (error) {
        // The labels may still come out, so let callers see which job it was.
        if (error instanceof NiimbotError) error.job = job;
        throw error;
      }
    }
  }

  async #json(path, signal) {
    return (await this.#fetch(path, { signal })).json();
  }

  #send(path, body, signal) {
    return this.#fetch(path, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
      signal,
    });
  }

  async #fetch(path, options) {
    let response;
    try {
      // No timeout: the browser may be asking the visitor for permission.
      response = await fetch(this.url + path, { ...options, credentials: "omit" });
    } catch (error) {
      if (options.signal?.aborted) throw error;
      if (await blockedByBrowser()) {
        throw new NiimbotError(
          "browser_blocked",
          "The browser blocks this site from reaching the printer. Allow access to apps on this device in the site settings.",
        );
      }
      throw new NiimbotError(
        "agent_unreachable",
        "The print agent is not running on this computer. Start it with: open-niimbot serve",
      );
    }
    if (response.ok) return response;
    const details = (await response.json().catch(() => null))?.error;
    throw new NiimbotError(
      details?.code ?? "error",
      details?.message ?? `The print agent answered with status ${response.status}.`,
    );
  }
}

/** Chromium asks visitors before a site may contact their own computer. */
async function blockedByBrowser() {
  try {
    const permission = await navigator.permissions.query({ name: "loopback-network" });
    return permission.state === "denied";
  } catch {
    return false; // this browser has no such permission
  }
}
