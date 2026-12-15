# Spike S-03 (Windows): load tdjson.dll and verify the pin

Throwaway code, std only. Loads the DLL by full path, checks getOption version and commit_hash, runs the JSON client loop to authorizationStateWaitTdlibParameters, and closes. Never sends setTdlibParameters, so there is no api_id and no network use. Results: docs/evidence/step4/tdlib-windows-validation.md

