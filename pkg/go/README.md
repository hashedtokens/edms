# EDMS Go Package

A small Go package that lets you test APIs through EDMS. It saves what you sent and what came back in a collection.

## What you need

- Go 1.22 or newer
- A running EDMS server

You don't need any outside libraries.

## How to use it

```go
package main

import (
    "fmt"
    "log"

    ht "github.com/hashedtokens/edms/pkg/go"
)

func main() {
    result, err := ht.Request(
        "https://httpbin.org/get",
        nil,
    )

    if err != nil {
        log.Fatal(err)
    }

    fmt.Println(string(result))
}
```

The import path will work once the package is merged and published.

## Settings

All settings are optional. To change them, pass `Options` to `Request()`.

| Setting | If you leave it out |
|---|---|
| Server | http://127.0.0.1:3000 |
| Collection | go-package |
| Method | GET when there's no payload, POST when there is |
| Headers | None |
| Timeout | 15 seconds |

For example:

```go
result, err := ht.Request(
    "https://httpbin.org/post",
    map[string]any{"message": "Hello"},
    ht.Options{
        Collection: "go-demo",
        Method: "POST",
    },
)
```

## What happens behind the scenes

1. The package sends your request to EDMS.
2. EDMS gives back a transaction ID.
3. The package keeps asking EDMS if the job is done.
4. When it is, you get the result as `json.RawMessage`, or an error if something went wrong.

EDMS is the one that calls the API and saves the data.

If the job finishes properly, status codes `0` and `104` count as success. Other failure codes give an error.

## Running the tests

From `pkg/go`:

```bash
go test -v ./...
go vet ./...
```

To test against a real EDMS server on Windows CMD:

```cmd
set "EDMS_TEST_SERVER=http://127.0.0.1:3300"
go test -v -run TestLiveEDMS -count=1
```

EDMS must be running, and its `/home` endpoint must be reachable on port 3000.

## What it can do for now

It only supports `test_and_insert` on collections. Each call waits until the result is ready.

The package isn't published yet. The maintainers need to review it first.