"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.EDMSClient = void 0;
class EDMSClient {
    baseUrl;
    constructor(baseUrl = "http://127.0.0.1:3000") {
        this.baseUrl = baseUrl.replace(/\/+$/, "");
    }
    async execute(payload, route) {
        const response = await fetch(`${this.baseUrl}/hashedtokens/edms/api/${route}/`, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify(payload),
        });
        if (!response.ok) {
            const errorText = await response.text();
            throw new Error(`EDMS request failed: ${response.status} - ${errorText}`);
        }
        const job = await response.json();
        if (!job.transaction_id) {
            throw new Error("EDMS did not return a transaction ID");
        }
        return this.waitForResult(job.transaction_id);
    }
    async waitForResult(transactionId) {
        const deadline = Date.now() + 60000;
        while (Date.now() < deadline) {
            await new Promise((resolve) => setTimeout(resolve, 300));
            const response = await fetch(`${this.baseUrl}/jobs/${encodeURIComponent(transactionId)}`);
            if (!response.ok) {
                throw new Error(`Could not retrieve job: ${response.status}`);
            }
            const job = await response.json();
            if (job.status === "done") {
                return job.result;
            }
            if (job.status === "failed" || job.status === "stalled") {
                throw new Error(job.error || `EDMS job ${job.status}: ${transactionId}`);
            }
            if (job.status !== "running") {
                throw new Error(`Unexpected EDMS job status: ${job.status}`);
            }
        }
        throw new Error(`EDMS job timed out: ${transactionId}`);
    }
    async test(options) {
        return this.execute({ ...options, ops: "test" }, "history");
    }
    async testAndInsert(options) {
        const { body, ...rest } = options;
        return this.execute({ ...rest, request_body: body, ops: "test_and_insert" }, "collections");
    }
    async insert(options) {
        return this.execute({ ...options, ops: "insert" }, "collections");
    }
}
exports.EDMSClient = EDMSClient;
exports.default = EDMSClient;
//# sourceMappingURL=index.js.map