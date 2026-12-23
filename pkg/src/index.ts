
export type HttpMethod =
  | "GET"
  | "POST"
  | "PUT"
  | "PATCH"
  | "DELETE"
  | "HEAD"
  | "OPTIONS";

export interface RequestOptions {
  endpoint_str: string;
  method: HttpMethod;
  body?: unknown;
  headers?: Record<string, string>;
  timeout_ms?: number;
  annotation?: string;
}

export interface CollectionOptions extends RequestOptions {
  collection: string;
  collection_annotation?: string;
  notes?: string;
  tags?: string[];
  collection_tags?: string[];
  return_response?: boolean;
}

export interface InsertOptions {
  endpoint_str: string;
  collection: string;
  request_body: unknown;
  response_body: unknown;
  method?: HttpMethod;
  request_headers?: Record<string, string>;
  response_headers?: Record<string, string>;
  annotation?: string;
  collection_annotation?: string;
  notes?: string;
  tags?: string[];
  collection_tags?: string[];
}

export class EDMSClient {
  private baseUrl: string;

  constructor(baseUrl = "http://127.0.0.1:3000") {
    this.baseUrl = baseUrl.replace(/\/+$/, "");
  }

  private async execute(payload: Record<string, unknown>, route: string) {
    const response = await fetch(
      `${this.baseUrl}/hashedtokens/edms/api/${route}/`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
      }
    );

    if (!response.ok) {
      const errorText = await response.text();
      throw new Error(
        `EDMS request failed: ${response.status} - ${errorText}`
      );
    }

    const job = await response.json();

    if (!job.transaction_id) {
      throw new Error("EDMS did not return a transaction ID");
    }

    return this.waitForResult(job.transaction_id);
  }

  private async waitForResult(transactionId: string) {
    const deadline = Date.now() + 60000;

    while (Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 300));

      const response = await fetch(
        `${this.baseUrl}/jobs/${encodeURIComponent(transactionId)}`
      );

      if (!response.ok) {
        throw new Error(`Could not retrieve job: ${response.status}`);
      }

      const job = await response.json();

      if (job.status === "done") {
        return job.result;
      }

      if (job.status === "failed" || job.status === "stalled") {
        throw new Error(
          job.error || `EDMS job ${job.status}: ${transactionId}`
        );
      }

      if (job.status !== "running") {
        throw new Error(`Unexpected EDMS job status: ${job.status}`);
      }
    }

    throw new Error(`EDMS job timed out: ${transactionId}`);
  }

  async test(options: RequestOptions) {
    return this.execute({ ...options, ops: "test" }, "history");
  }

  async testAndInsert(options: CollectionOptions) {
    const { body, ...rest } = options;

    return this.execute(
      { ...rest, request_body: body, ops: "test_and_insert" },
      "collections"
    );
  }

  async insert(options: InsertOptions) {
    return this.execute({ ...options, ops: "insert" }, "collections");
  }
}

export default EDMSClient;
