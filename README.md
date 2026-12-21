# Switchboard

Switchboard is a Rust WASM migration of [Bitcoin Switch](https://github.com/lnbits/bitcoinswitch_extension/tree/48111555a9816eb19bed92abce65ce96d15d86de) by Ben Arc, BlackCoffee, Vlad Stan, DNI and contributors. Use an isolated LNbits instance, FakeWallet and a simulator only. This build has no production safety certification.

## Managing a device

Choose **New device**, a Lightning wallet and SAT or a three-letter fiat currency. Each device can have up to 32 unique pins with labels, prices, pulse lengths in milliseconds and optional comments. Variable pins scale the duration with the actual sats paid relative to the quoted price. The maximum payment is bounded by both 100 times the price and a one-hour pulse. The callback checks current prices again. A changed exchange rate can require a new quote.

Share the public page or a pin-specific LNURL Pay QR. A protected device requires the web page so the activation password never travels in a URL or invoice comment. The page uses Web Crypto to derive a 256-bit activation secret with PBKDF2-SHA256, 600,000 iterations and a random salt. The server stores its SHA-256 digest. Use a unique random password and TLS. Treat the derived proof as a bearer credential. The disposable option signals wallet storage preferences under LUD-11.

A device must poll within 30 seconds before a new invoice can be issued. The organizer can also queue a manual test with a single-use trigger. Pause, delete, re-pair and configuration changes invalidate outstanding commands and old invoice authorizations. Deletion retains records for payment reconciliation. The activity list shows payment and delivery states separately. Search and CSV export cover the current page.

## Simulator protocol

The original shared WebSocket transport cannot authenticate commands. Switchboard requests no WebSocket permissions. Existing firmware needs a compatible HTTPS client.

1. Choose **Pair simulator** and generate a token. Store the token privately when it appears. Only the hash is retained by the server. Re-pair to revoke a lost token.
2. POST JSON to the displayed `/api/v1/ext/switchboard/poll/{device-id}` URL using validated HTTPS. The disposable test host uses loopback HTTP. Send the 64-hex-character `token` and a positive, strictly increasing `sequence` up to 9007199254740991. Persist the counter before each request. Skip used numbers after a timeout.
3. Accept a response only for the current sequence. The `command` is null or an object containing `id`, `pin`, `duration` in milliseconds, optional `comment` and `expires` in UTC Unix seconds. Ignore expired commands. Validate the pin and duration against local limits. Persist each consumed ID before simulating a pulse. Treat comments as untrusted text.
4. Send the consumed command ID as `ack` in the next poll. Claims are committed before returning a response. An interrupted claim is never replayed. A missing acknowledgment leaves delivery uncertain. Review it manually.

A payment event and receipt refresh both verify the invoice binding. Only the first successful transition can enqueue a command. An offline device, a stale configuration, an invoice older than five minutes or a full queue blocks activation. Unclaimed commands expire after one minute. Check the owner activity and payment ledger before considering any manual intervention. An interrupted invoice in the issuing state requires manual investigation. No automated refunds or physical-device guarantees are provided.

## Verification

Use Rust 1.96.1, Node.js 24 and Python 3.12. Set `LNBITS_CORE_PATH` to an isolated checkout of [LNbits dev](https://github.com/lnbits/lnbits/commit/65ac92cb83845e841560c122f2f4f53720c8f9ae).

```sh
rustup target add wasm32-wasip2
(cd "$LNBITS_CORE_PATH" && uv sync --locked && npm ci --ignore-scripts && npx playwright install chromium)
make check
make test-integration PYTHON="$LNBITS_CORE_PATH/.venv/bin/python"
(cd dist && shasum -a 256 -c SHA256SUMS)
```

CI builds the component from source and runs the same tests. The host fixture installs a temporary archive, checks permissions and exports, and exercises reactivation, payment settlement, failed authorization, multiple pins, variable duration, fiat conversion, duplicate rejection and pairing rotation. Chromium tests the LNbits wrapper at 1440 and 390 pixels. No hardware, external exchange-rate provider or production wallet is used.

The original MIT license is in [LICENSE](LICENSE). The host harness and bridge adapt code from LNbits offlinepos and twentyone under the other included licenses.
