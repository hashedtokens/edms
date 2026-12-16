# HashedTokens EDMS

A JavaScript and TypeScript npm package that provides a simple client for interacting with the **HashedTokens EDMS API**.

The package allows developers to provide API endpoints and request parameters through JavaScript. It communicates with the EDMS backend and helps execute API requests, store their results in EDMS History or Collections, and insert existing request and response data.

It supports both **Node.js applications and browser-based applications**.

## Features

- Execute API requests and save their results in EDMS History.
- Execute API requests and store their results in EDMS Collections.
- Insert existing request and response data into EDMS Collections.
- Automatically poll EDMS jobs and retrieve their results.
- Support for GET, POST, PUT, PATCH, DELETE, HEAD, and OPTIONS methods.
- TypeScript type definitions.
- CommonJS and ES Module support.
- Browser-ready JavaScript bundle.

## Project Workflow

1. Install the EDMS npm package in your Node.js or frontend project.
2. Initialize the EDMS client with the EDMS backend URL.
3. Provide the API endpoint and required request parameters.
4. Call the required package method.
5. The package sends the request to the EDMS backend.
6. EDMS processes the request and stores the relevant information.
7. Retrieve the result and view the saved data in EDMS.

## Requirements

- Node.js 18 or later.
- A running HashedTokens EDMS backend.
- Access to the EDMS API.

The default backend URL is:

```text
http://127.0.0.1:3000
```

You can provide a different backend URL when initializing the client.

## Installation

After the package is published to npm:

```bash
npm install hashedtokens-edms
```

For local testing before publication, install the generated package archive:

```bash
npm install ../pkg/hashedtokens-edms-1.0.0.tgz
```

## Usage

### 1. Initialize the EDMS Client

Import and initialize the client:

**CommonJS:**

```javascript
const { EDMSClient } = require("hashedtokens-edms");

const client = new EDMSClient("http://127.0.0.1:3000");
```

**ES Modules:**

```javascript
import { EDMSClient } from "hashedtokens-edms";

const client = new EDMSClient("http://127.0.0.1:3000");
```

### 2. Test an API and Save to History

Use the `test()` method to execute an API request and save its result in EDMS History.

```javascript
const result = await client.test({
    endpoint_str: "https://jsonplaceholder.typicode.com/posts/1",
    method: "GET"
});

console.log(result);
```

### 3. Test an API and Save to a Collection

Use `testAndInsert()` to execute an API request and save the result in an EDMS Collection.

```javascript
const result = await client.testAndInsert({
    endpoint_str: "https://jsonplaceholder.typicode.com/posts/1",
    method: "GET",
    collection: "API Testing",
    body: {
        userId: 1
    },
    notes: "Testing JSONPlaceholder API",
    tags: ["testing", "demo"]
});

console.log(result);
```

### 4. Insert Existing Request and Response Data

Use `insert()` when the request and response data are already available and you want to store them in an EDMS Collection without executing the endpoint through EDMS.

```javascript
const result = await client.insert({
    endpoint_str: "https://example.com/api",
    collection: "API Testing",
    method: "GET",
    request_body: {
        userId: 1
    },
    response_body: {
        status: "success",
        message: "Sample response"
    },
    notes: "Inserted existing API data"
});

console.log(result);
```

## Available Methods

| Method | Description |
|---|---|
| `test(options)` | Executes an API request and saves the result in EDMS History. |
| `testAndInsert(options)` | Executes an API request and saves the result in an EDMS Collection. |
| `insert(options)` | Inserts existing request and response data into an EDMS Collection. |

## Configuration Options

### RequestOptions

Used by `test()`.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `endpoint_str` | string | Yes | API endpoint URL. |
| `method` | HttpMethod | Yes | HTTP request method. |
| `body` | unknown | No | Request body. |
| `headers` | Record<string, string> | No | Request headers. |
| `timeout_ms` | number | No | Request timeout in milliseconds. |
| `annotation` | string | No | Additional annotation. |

### CollectionOptions

Used by `testAndInsert()`.

Includes the `RequestOptions` parameters, along with:

| Parameter | Type | Required | Description |
|---|---|---|---|
| `collection` | string | Yes | Name of the EDMS Collection. |
| `collection_annotation` | string | No | Collection description or annotation. |
| `notes` | string | No | Additional notes. |
| `tags` | string[] | No | Tags for the stored record. |
| `collection_tags` | string[] | No | Tags for the Collection. |
| `return_response` | boolean | No | Whether to return the API response. |

### InsertOptions

Used by `insert()`.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `endpoint_str` | string | Yes | API endpoint URL. |
| `collection` | string | Yes | Name of the EDMS Collection. |
| `request_body` | unknown | Yes | Existing request data. |
| `response_body` | unknown | Yes | Existing response data. |
| `method` | HttpMethod | No | HTTP request method. |
| `request_headers` | Record<string, string> | No | Existing request headers. |
| `response_headers` | Record<string, string> | No | Existing response headers. |
| `annotation` | string | No | Additional annotation. |
| `collection_annotation` | string | No | Collection description or annotation. |
| `notes` | string | No | Additional notes. |
| `tags` | string[] | No | Tags for the stored record. |
| `collection_tags` | string[] | No | Tags for the Collection. |

## Browser Integration

The package also provides a browser-ready JavaScript bundle.

Include the generated bundle in your HTML:

```html
<script src="./node_modules/hashedtokens-edms/dist/edms.min.js"></script>
```

Initialize the client using the browser global:

```html
<script>
    const client = new EDMS.EDMSClient(
        "http://127.0.0.1:3000"
    );

    async function testEDMS() {
        try {
            const result = await client.test({
                endpoint_str: "https://example.com",
                method: "GET"
            });

            console.log(result);
        } catch (error) {
            console.error("EDMS Error:", error.message);
        }
    }
</script>
```

Call `testEDMS()` to execute the example.

For browser applications, the EDMS backend must be reachable from the browser, and its CORS configuration must allow the application's origin.

## Response Handling

The package automatically handles EDMS job polling.

After submitting an operation, EDMS returns a transaction ID. The package uses that ID to check the job status and returns the result when processing is complete.

A successful operation can return a response similar to:

```json
{
    "status": {
        "code": 0,
        "message": "All good",
        "name": "OK"
    },
    "endpoint_created": true,
    "endpoint_id": "E0002-AAA"
}
```

An identical request may return status code `104`, indicating that the request already exists and was not added again.

## Error Handling

Use `try...catch` to handle errors:

```javascript
try {
    const result = await client.test({
        endpoint_str: "https://example.com",
        method: "GET"
    });

    console.log(result);

} catch (error) {
    console.error("EDMS request failed:", error.message);
}
```

The package throws an error when the EDMS request fails, a job cannot be retrieved, an unexpected job status is received, or the job times out.

## Development

Clone the repository:

```bash
git clone https://github.com/hashedtokens/edms.git
```

Navigate to the package directory:

```bash
cd edms/pkg
```

Install development dependencies:

```bash
npm install
```

Build the package:

```bash
npm run build
```

The build generates:

- `dist/index.js` – CommonJS build.
- `dist/index.mjs` – ES Module build.
- `dist/index.d.ts` – TypeScript declarations.
- `dist/edms.min.js` – Browser-ready JavaScript bundle.

## Testing the Package Locally

Generate an npm package archive:

```bash
npm pack
```

Install the generated archive in another Node.js project:

```bash
npm install ../pkg/hashedtokens-edms-1.0.0.tgz
```

Run your test application:

```bash
node index.js
```

Make sure the EDMS backend is running before testing API operations.

## Demo Files

The package repository includes demonstration files:

- `demo.js` – Demonstrates Node.js integration.
- `index.html` – Demonstrates browser integration.

These examples show how to initialize the EDMS client and execute API operations.

## Documentation

For complete information about EDMS API endpoints, parameters, and operations, refer to the official documentation:

[EDMS API Documentation](https://github.com/hashedtokens/edms/wiki/EDMS-API)

## License

ISC