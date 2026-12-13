# Node providers

**English** · [简体中文](provider-management.zh-CN.md)

Check the node in Settings → Models. Credentials, provider definitions and global defaults are independent per node. You can configure them before creating projects or sessions.

## Models and reasoning

In **Settings → Models**, check the node first. Search by provider, model ID or display name. Click the count to expand a provider. Each provider shows up to 5 models per page. Filter by **Recent** or **Favorites**.

1. Open **Settings → Models → Add Provider**. In **Basic mode**, enter a preset provider's key or choose **Sign In to Subscription**. If prompted, select **Install rpi-provider**. Choose **Open Authorization Page**, authorize in the browser, paste the callback URL or code and click **Finish Sign-In**.
2. In **Advanced mode**, choose **Add custom provider**. Enter its ID, URL, protocol and credentials. Select **Fetch Models**, check the models and click **Add to Draft**, or enter them manually. Each provider supports up to 128 custom models.
3. Edit a model to check input types, reasoning and token limits. **Test connection and model** sends a short request that may incur charges. Select **Done Editing Model** or **Finish batch** to return to the form.
4. **Save Changes** and **Save Only** write the configuration. **Save and switch this session** also requests a switch after verification and updates the node default. For reasoning alone, apply the change to the session. If a saved model is missing, choose **Reload Idle Hosts** after the task finishes.

On the RPI welcome screen, selections stay with the new draft for this node and project. Browsing creates no session. Sending the first message creates one and verifies the model, then the reasoning level. If verification fails, keep the draft and use **Verify New Conversation** before retrying.

The panel lists the selected agent’s models on the right and marks the current one with a check. Click or drag the slider at the bottom to adjust reasoning. In an RPI session, changing the model or reasoning level also updates the corresponding node default. Other sessions keep their selections. During a run, settings wait until idle. Click the undo icon (**Discard pending settings**) to cancel. To change only the default for new conversations, click **Change** beside **Global Default Model**.

[Message delivery and recovery](codex-interactions.md)

## Sign in or add a service

The picker combines the model catalog with `rpi-provider` version 0.1.15+ `/providers`, including signed-out providers. Search or browse subscriptions, vendors, gateways and local services.

- Check the preset ID and choose **Save API Key** or save and choose a model. Standalone credentials for built-ins go into `auth.json`.
- For ChatGPT/Codex or Google Antigravity, the node verifies and installs the global extension if needed. Legacy `rpi-providers` is recognized. Copy the full callback URL even if localhost fails to load. Signing in again replaces that subscription's credentials.
- Node-side rpi handles OAuth. The entries are `openai-codex` and `antigravity`, separate from the `openai` key. Antigravity requires `RPI_ANTIGRAVITY_OAUTH_CLIENT_ID` and `RPI_ANTIGRAVITY_OAUTH_CLIENT_SECRET` in the extension build or node environment.

### Custom providers

Use a unique ID, display name, HTTP(S) base URL and `anthropic-messages`, `openai-completions` or `openai-responses`. Ollama, llama.cpp and LM Studio may appear locally. Leave the key empty for unauthenticated services. For a remote node, save the address first and fetch models from Manage so the node can reach it.

Filter by ID and selected or missing models, select across pages and opt into updating existing parameters. Verify names, reasoning, ordered levels, text/image inputs, context and maximum output. Missing capability fields preserve values. Batch editing handles reasoning, context and output. Saved credentials test from the node and newly entered keys test from desktop. Save changed protocols or addresses before testing with node credentials.

## Verify and remove

Wait for readback of revision and fields. Refresh before retrying unknown writes. Credential status indicates source and type only. Check actual availability in the runtime menu after reloading idle hosts. Environment, launch arguments and built-ins can affect it. Confirm the intended session after switching.

**Delete Configuration Credentials** clears only `models.json` / `apiKey`, keeping headers, models and settings. **Delete Authorization Credentials** clears the corresponding `auth.json` entry. Confirm the source first. Replacing an authorization key may overwrite subscription login. Revoke OAuth separately at the provider. Undo a pending model removal before saving. Removing a custom provider deletes its definition and embedded credentials while preserving independent authorization.

## Files, concurrency and privacy

The owner captures absolute `RPI_CODING_AGENT_DIR` or the native default `~/.rpi/agent` at creation. Invalid configuration fails. Definitions and credentials replace one file atomically per operation. Unknown fields, object order and advanced fields for matching model IDs survive. Comments and layout may change. IDs cannot be renamed directly. Removed or replaced IDs lose advanced fields. Unsupported protocols, missing metadata, incompatible types and duplicate keys block editing. Correct the node file first. Saving leaves the runtime version untouched.

The opaque revision covers both files and an owner salt. External writes or restarts invalidate old revisions. Owner gates, leases, cross-owner locks and pre-write checks coordinate cooperating writers. Private staged files are synced before replacement. Unix files use 0600 and Windows inherits ACLs. Protect plaintext credentials. Links, reparse points, special files, oversize inputs and invalid paths are rejected.

Base URLs exclude credentials, whitespace, query and fragment. Saving does not contact the service. Keys are literals without command or environment expansion. Existing keys and headers stay redacted. Secret drafts are cleared on submit, cancellation, target change or unmount. Recover only nonsecret drafts. Timeouts block further writes pending refresh. Use trusted HTTPS or a secure tunnel for remote administration.

## API and tests

Under `/api/v1/providers`, GET returns the redacted catalog and revision. POST requires `expectedRevision`. Use `?modelCapabilities=1` for full metadata. POST `/probe?modelCapabilities=1` with `models` returns capabilities or IDs on older nodes. GET `/available` lists supported IDs. POST `/release-idle-hosts` with `{}`, `/install-extension` with explicit consent or `/subscription/{start,exchange,cancel}` for OAuth.

[Contract](../../crates/foundation/work-node-api/src/api/providers.rs) · [Owner](../../crates/node/work-node-runtime/src/workspace/providers.rs) · [Client](../../crates/client/work-client/src/providers.rs) · [Desktop](../../apps/work-desktop/src/provider_settings.rs) · [File tests](../../crates/node/work-node-runtime/src/workspace/providers/tests.rs) · [Service tests](../../crates/transport/work-node-service/tests/provider_management.rs) · [Workspace tests](../../tests/README.md)

Check real account authorization, model availability and costs on the target node.
