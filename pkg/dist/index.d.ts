export type HttpMethod = "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS";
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
export declare class EDMSClient {
    private baseUrl;
    constructor(baseUrl?: string);
    private execute;
    private waitForResult;
    test(options: RequestOptions): Promise<any>;
    testAndInsert(options: CollectionOptions): Promise<any>;
    insert(options: InsertOptions): Promise<any>;
}
export default EDMSClient;
//# sourceMappingURL=index.d.ts.map