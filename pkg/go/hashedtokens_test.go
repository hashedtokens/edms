package hashedtokens

import (
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"testing"
	"time"
)

func TestRequest(t *testing.T) {
	for _, code := range []int{0, 104, 105} {
		t.Run(fmt.Sprint(code), func(t *testing.T) {
			polls := 0
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				switch r.URL.Path {
				case "/hashedtokens/edms/api/collections/":
					var body map[string]any
					if r.Method != "POST" || r.Header.Get("Content-Type") != "application/json" || json.NewDecoder(r.Body).Decode(&body) != nil || body["ops"] != "test_and_insert" || body["endpoint_str"] != "https://example.com" || body["method"] != "GET" || body["collection"] != "go-package" || body["return_response"] != true {
						t.Error("incorrect EDMS request")
						w.WriteHeader(400)
						return
					}
					w.WriteHeader(202)
					fmt.Fprint(w, `{"transaction_id":"tx-1"}`)
				case "/jobs/tx-1":
					polls++
					if polls == 1 {
						fmt.Fprint(w, `{"status":"running"}`)
						return
					}
					fmt.Fprintf(w, `{"status":"done","result":{"status":{"code":%d},"response":{"status":200}}}`, code)
				default:
					http.NotFound(w, r)
				}
			}))
			defer server.Close()
			result, err := Request("https://example.com", nil, Options{Server: server.URL})
			if (err != nil) != (code == 105) || len(result) == 0 {
				t.Fatalf("code %d: result=%s err=%v", code, result, err)
			}
		})
	}
}

func TestTimeout(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method == "POST" {
			w.WriteHeader(202)
			fmt.Fprint(w, `{"transaction_id":"tx-1"}`)
			return
		}
		fmt.Fprint(w, `{"status":"running"}`)
	}))
	defer server.Close()
	if _, err := Request("https://example.com", nil, Options{Server: server.URL, Timeout: 100 * time.Millisecond}); err == nil {
		t.Fatal("expected timeout")
	}
}

// Set EDMS_TEST_SERVER to run against an actual EDMS instance. The target URL
// is resolved by EDMS itself (port 3000 inside the test container).
func TestLiveEDMS(t *testing.T) {
	server := os.Getenv("EDMS_TEST_SERVER")
	if server == "" {
		t.Skip("set EDMS_TEST_SERVER to enable live testing")
	}
	result, err := Request("http://127.0.0.1:3000/home", nil, Options{Server: server, Collection: "go-package-validation"})
	if err != nil {
		t.Fatalf("result=%s err=%v", result, err)
	}
	var got struct {
		EndpointID string `json:"endpoint_id"`
		Response   struct {
			Status int `json:"status"`
		} `json:"response"`
	}
	if err := json.Unmarshal(result, &got); err != nil || got.EndpointID == "" || got.Response.Status != 200 {
		t.Fatalf("expected saved endpoint and target HTTP 200: %s", result)
	}
	t.Logf("EDMS result: %s", result)
}
