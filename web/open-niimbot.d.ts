export declare const DEFAULT_URL: string;

export type FieldValues = Record<string, string | number>;

export interface LabelRequest {
  /** Exactly one of template, label or image is required. */
  template?: string;
  /** A label in the JSON format that the designer saves. */
  label?: object;
  /** A data:image/...;base64 URI that fills the label. */
  image?: string;
  /** Label size in mm, only used with image. */
  width?: number;
  height?: number;
  dither?: boolean;
  /** Values for one label. */
  fields?: FieldValues;
  /** Values for several labels, one entry each. Use instead of fields. */
  records?: FieldValues[];
}

export interface PrintRequest extends LabelRequest {
  copies?: number;
  /** Darkness from 1 to 5. */
  density?: number;
}

export interface Job {
  id: string;
  state: "queued" | "printing" | "done" | "failed";
  done: number;
  total: number;
  error: { code: string; message: string } | null;
}

export interface PrinterStatus {
  state: "ready" | "printing" | "attention" | "unavailable";
  error?: { code: string; message: string };
  model?: string;
  serial?: string;
  firmware?: string;
  hardware?: string;
  battery?: number | null;
  lid_closed?: boolean | null;
  labels_loaded?: boolean | null;
  roll_total?: number | null;
  roll_used?: number | null;
}

export interface TemplateSummary {
  name: string;
  width: number;
  height: number;
  fields: string[];
}

export declare class NiimbotError extends Error {
  code: string;
  job: Job | null;
}

export declare class OpenNiimbot {
  constructor(options?: { url?: string; pollInterval?: number });
  status(): Promise<PrinterStatus>;
  templates(): Promise<TemplateSummary[]>;
  preview(request: LabelRequest): Promise<Blob>;
  print(
    request: PrintRequest,
    options?: { onProgress?: (job: Job) => void; signal?: AbortSignal },
  ): Promise<Job>;
}
