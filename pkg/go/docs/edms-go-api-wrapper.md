\# EDMS Go API Wrapper: How I Built It



Date: December 31, 2026



\## The goal



Make EDMS easy to use from Go, without rebuilding what EDMS already does.



I dropped my old custom WebSocket code. The package now checks on jobs the way the EDMS API Wiki describes.



\## The function



```go

func Request(

&#x20;   endpoint string,

&#x20;   payload any,

&#x20;   options ...Options,

) (json.RawMessage, error)

```



You give it an endpoint and, if needed, a payload and one set of options.



\## How it works



The package sends a POST request to:



`/hashedtokens/edms/api/collections/`



For example:



```json

{

&#x20;   "ops": "test\_and\_insert",

&#x20;   "endpoint\_str": "https://httpbin.org/get",

&#x20;   "method": "GET",

&#x20;   "collection": "go-package",

&#x20;   "return\_response": true

}

```



EDMS replies with a transaction ID. The package uses it to get the result:



`GET /jobs/{transaction\_id}`



It checks every 300 milliseconds until the job is done, then returns the result and checks the status code.



By default it waits up to 15 seconds. If time runs out, your program stops waiting, but the job isn't cancelled in EDMS.



\## Testing



I tested on Windows with Go 1.27.0.



| Test | Result |

|---|---|

| Successful request (0) | Passed |

| Duplicate QP (104) | Passed |

| EDMS failure (105) | Passed |

| Timeout | Passed |

| go vet | Passed |

| Live EDMS integration | Passed |



The status and timeout tests used a fake server.



The live test used EDMS running in Docker, calling its `/home` endpoint. It returned HTTP 200, status code 0 and endpoint ID `E0018-AAA`.



\## What's different from before



\- No more custom WebSocket client

\- No more internal goroutines or result channels

\- Settings now go in a simple `Options` struct

\- Results come from the EDMS jobs endpoint

\- The code went from 603 lines to 128



\## What's missing



Only `test\_and\_insert` works for now.



I'd like the maintainers to review the approach of waiting and checking for results. I haven't separately tested duplicates on a live server, or tried Go 1.22 itself.



\## Links



EDMS API Wiki:

https://github.com/hashedtokens/edms/wiki/EDMS-API



Old version:

https://github.com/hashedtokens/edms/pull/94