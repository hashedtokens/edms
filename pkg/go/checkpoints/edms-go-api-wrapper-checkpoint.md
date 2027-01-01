# EDMS Go Package: Where Things Stand

**Date:** December 31, 2026
**Branch:** `feature/go-edms-package`
**Merging into:** `tmp`

## Done

-  Read the EDMS API Wiki
-  Made the old Go code simpler
-  Removed the custom WebSocket code
-  Got results through the jobs endpoint
-  Added timeout and request settings
-   Unit tests passed
-  `go vet` passed
-  Live EDMS test passed

## Live test

- **EDMS server:** http://127.0.0.1:3300
- **Endpoint tested:** http://127.0.0.1:3000/home
- **Collection:** `go-package-validation`
- **Endpoint ID:** `E0018-AAA`
- **HTTP status:** 200
- **EDMS status:** 0 (OK)

## Left to do

-  Check the docs one last time
-  Commit and push the new version