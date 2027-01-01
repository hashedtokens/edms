package hashedtokens

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/url"
	"strings"
	"time"
)

// Options overrides the defaults for Request. Zero values use defaults.
type Options struct {
	Server     string
	Collection string
	Method     string
	Headers    map[string]string
	Timeout    time.Duration
}

// Request asks EDMS to run and store a target API call, then returns its job result.
// A duplicate QP (104) is a valid result, just as a new QP (0) is.
func Request(endpoint string, payload any, options ...Options) (json.RawMessage, error) {
	var o Options
	if len(options) > 1 {
		return nil, fmt.Errorf("provide at most one Options value")
	}
	if len(options) == 1 {
		o = options[0]
	}
	if o.Server == "" {
		o.Server = "http://127.0.0.1:3000"
	}
	if o.Collection == "" {
		o.Collection = "go-package"
	}
	if o.Method == "" {
		o.Method = http.MethodGet
		if payload != nil {
			o.Method = http.MethodPost
		}
	}
	if o.Timeout == 0 {
		o.Timeout = 15 * time.Second
	}
	ctx, cancel := context.WithTimeout(context.Background(), o.Timeout)
	defer cancel()
	server := strings.TrimRight(o.Server, "/")
	body := map[string]any{
		"ops": "test_and_insert", "endpoint_str": endpoint,
		"method": strings.ToUpper(o.Method), "collection": o.Collection,
		"return_response": true,
	}
	if payload != nil {
		body["request_body"] = payload
	}
	if len(o.Headers) != 0 {
		body["headers"] = o.Headers
	}
	data, err := json.Marshal(body)
	if err != nil {
		return nil, err
	}
	var accepted struct {
		TransactionID string `json:"transaction_id"`
	}
	if err := call(ctx, http.MethodPost, server+"/hashedtokens/edms/api/collections/", data, &accepted); err != nil {
		return nil, err
	}
	if accepted.TransactionID == "" {
		return nil, fmt.Errorf("EDMS did not return a transaction_id")
	}
	for {
		var job struct {
			Status string          `json:"status"`
			Result json.RawMessage `json:"result"`
			Error  string          `json:"error"`
		}
		if err := call(ctx, http.MethodGet, server+"/jobs/"+url.PathEscape(accepted.TransactionID), nil, &job); err != nil {
			return nil, err
		}
		switch job.Status {
		case "done", "failed":
			var result struct {
				Status struct {
					Code *int   `json:"code"`
					Name string `json:"name"`
				} `json:"status"`
			}
			if err := json.Unmarshal(job.Result, &result); err != nil || result.Status.Code == nil {
				return job.Result, fmt.Errorf("EDMS job %s: %s (missing result status)", job.Status, job.Error)
			}
			if job.Status == "done" && (*result.Status.Code == 0 || *result.Status.Code == 104) {
				return job.Result, nil
			}
			return job.Result, fmt.Errorf("EDMS %s (%d): %s", result.Status.Name, *result.Status.Code, job.Error)
		case "running":
			select {
			case <-ctx.Done():
				return nil, ctx.Err()
			case <-time.After(300 * time.Millisecond):
			}
		default:
			return job.Result, fmt.Errorf("unexpected EDMS job status %q", job.Status)
		}
	}
}

func call(ctx context.Context, method, endpoint string, body []byte, result any) error {
	req, err := http.NewRequestWithContext(ctx, method, endpoint, bytes.NewReader(body))
	if err != nil {
		return err
	}
	if method == http.MethodPost {
		req.Header.Set("Content-Type", "application/json")
	}
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		return err
	}
	defer res.Body.Close()
	if res.StatusCode < 200 || res.StatusCode >= 300 {
		return fmt.Errorf("EDMS HTTP %d", res.StatusCode)
	}
	return json.NewDecoder(res.Body).Decode(result)
}
