use lnbits::extension::host as h;
use serde_json::{Value as V, json};
wit_bindgen::generate!({path:"wasm/switchboard.wit",world:"switchboard", generate_all});
type Res<T = V> = Result<T, &'static str>;
const APP: &str = "switchboard";
const E: &str = "entries";
const O: &str = "orders";
fn id() -> String {
    h::random_id(&h::RandomIdRequest { prefix: "r".into() }).id
}
fn now() -> u64 {
    h::now().timestamp
}
fn text<'a>(v: &'a V, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("").trim()
}
fn field<'a>(v: &'a V, k: &str) -> Res<&'a str> {
    let t = text(v, k);
    if t.is_empty() || t.len() > 2000 {
        return Err("Missing or invalid field");
    }
    Ok(t)
}
fn num(v: &V, k: &str) -> u64 {
    v[k].as_u64()
        .or_else(|| text(v, k).parse().ok())
        .unwrap_or_default()
}
fn bounded(v: &V, k: &str, max: u64) -> Res<u64> {
    let n = num(v, k);
    if n == 0 || n > max {
        Err("Amount out of range")
    } else {
        Ok(n)
    }
}
fn tx<T>(f: impl FnOnce(&str) -> Res<T>) -> Res<T> {
    let t = h::storage_start_transaction();
    match f(&t.tx_id) {
        Ok(x) if h::storage_commit_transaction(&t).ok => Ok(x),
        Ok(_) => Err("Commit uncertain"),
        Err(e) => {
            h::storage_rollback_transaction(&t);
            Err(e)
        }
    }
}
fn decode(row: &V) -> Res {
    serde_json::from_str(text(row, "data_json")).map_err(|_| "Invalid record")
}
fn get(table: &str, key: &str, t: Option<&str>) -> Res {
    if key.is_empty() || key.len() > 128 {
        return Err("Invalid ID");
    }
    let r = h::storage_get(&h::StorageGetRequest {
        table: table.into(),
        id: key.into(),
        tx_id: t.map(Into::into),
    });
    decode(&serde_json::from_str(&r.data_json.ok_or("Not found")?).map_err(|_| "Invalid row")?)
}
fn put(table: &str, v: &V, t: Option<&str>) -> Res<()> {
    let row = json!({"id":field(v,"id")?,"wallet":text(v,"wallet"),"parent":text(v,"parent"),"provider":text(v,"provider"),"data_json":v.to_string()});
    if !h::storage_set(&h::StorageSetRequest {
        table: table.into(),
        data_json: row.to_string(),
        tx_id: t.map(Into::into),
    })
    .ok
    {
        return Err("Storage failed");
    }
    Ok(())
}
fn change(table: &str, key: &str, f: impl FnOnce(&mut V) -> Res<()>) -> Res {
    tx(|t| {
        let mut v = get(table, key, Some(t))?;
        f(&mut v)?;
        put(table, &v, Some(t))?;
        Ok(v)
    })
}
fn rows(table: &str, filter: V, offset: u32) -> Res<Vec<V>> {
    let r = h::storage_get_paginated(&h::StoragePaginatedRequest {
        table: table.into(),
        filters_json: filter.to_string(),
        search: String::new(),
        search_fields: vec![],
        sort_by: "id".into(),
        descending: false,
        limit: 100,
        offset,
        tx_id: None,
    });
    let page: Vec<V> = serde_json::from_str(&r.rows_json).map_err(|_| "Invalid list")?;
    page.iter().map(decode).collect()
}
fn wallet_list() -> Vec<V> {
    h::list_user_wallets(&h::WalletsRequest {
        wallet_type: Some("lightning".into()),
    })
    .wallets
    .into_iter()
    .map(|w| json!({"id":w.id,"name":w.name,"type":w.wallet_type,"ready":w.receiving_ready}))
    .collect()
}
fn owner_view(mut v: V) -> V {
    if v["delivery"].is_string() {
        v["delivery"] = delivery(&v);
    }
    for k in ["passwordHash", "deviceHash", "queue", "pr"] {
        v.as_object_mut().unwrap().remove(k);
    }
    v
}
fn dashboard(v: V) -> Res {
    let offset = num(&v, "offset").min(1_000_000) as u32;
    let devices = rows(E, json!({}), offset)?;
    let more = devices.len() == 100;
    let entries: Vec<_> = devices
        .into_iter()
        .filter(|e| e["deleted"] != true)
        .map(owner_view)
        .collect();
    let orders: Vec<_> = rows(O, json!({}), offset)?
        .into_iter()
        .map(owner_view)
        .collect();
    Ok(
        json!({"more":more||orders.len()==100,"entries":entries,"orders":orders,"wallets":wallet_list()}),
    )
}
fn manage(v: V) -> Res {
    match text(&v, "action") {
        "create" => {
            let origin = field(&v, "origin")?;
            let url = url::Url::parse(origin).map_err(|_| "Invalid origin")?;
            if url.origin().ascii_serialization() != origin
                || !(url.scheme() == "https"
                    || url.scheme() == "http"
                        && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
            {
                return Err("Use the LNbits HTTPS origin");
            }
            let wallet = text(&v, "wallet");
            if !wallet_list().iter().any(|w| w["id"] == wallet) {
                return Err("Select an owned wallet");
            }
            let mut e = json!({"id":id(),"origin":origin,"title":field(&v,"title")?,"description":text(&v,"description"),"wallet":wallet,"active":true,"created":now()});
            configure(&mut e, &v)?;
            put(E, &e, None)?;
            Ok(owner_view(e))
        }
        "edit" => {
            if !wallet_list().iter().any(|w| w["id"] == v["wallet"]) {
                return Err("Select an owned Lightning wallet");
            }
            Ok(owner_view(change(E, field(&v, "id")?, |e| {
                ensure_current(e, &v)?;
                e["title"] = json!(field(&v, "title")?);
                e["description"] = json!(text(&v, "description"));
                e["wallet"] = v["wallet"].clone();
                configure(e, &v)
            })?))
        }
        "toggle" | "delete" => Ok(owner_view(change(E, field(&v, "id")?, |e| {
            ensure_current(e, &v)?;
            e["deleted"] = json!(v["action"] == "delete");
            e["active"] = json!(e["active"] != true && e["deleted"] != true);
            invalidate(e);
            Ok(())
        })?)),
        "pair" => {
            let pair = lightning::random_secret_and_hash(lightning::RandomSecretAndHashRequest {
                length: 32,
            });
            change(E, field(&v, "id")?, |e| {
                ensure_current(e, &v)?;
                invalidate(e);
                e["deviceHash"] = json!(pair.hash);
                e["sequence"] = json!(0);
                Ok(())
            })?;
            Ok(json!({"token":pair.secret}))
        }
        "trigger" => trigger(&v),
        "recover" => receipt(v),
        _ => Err("Unknown action"),
    }
}
fn ensure_current(e: &V, v: &V) -> Res<()> {
    if e["deleted"] == true || e["revision"] != v["revision"] {
        return Err("Device changed. Refresh first");
    }
    Ok(())
}
fn invalidate(e: &mut V) {
    e["revision"] = json!(id());
    e["trigger"] = json!(id());
    e["lastSeen"] = V::Null;
    e["queue"] = json!([]);
}
fn active(key: &str) -> Res {
    let e = get(E, key, None)?;
    if e["active"] != true {
        return Err("Disabled");
    }
    Ok(e)
}
fn public(e: &V) -> V {
    let mut out = json!({});
    for k in [
        "title",
        "description",
        "currency",
        "switches",
        "protected",
        "salt",
    ] {
        if !e[k].is_null() {
            out[k] = e[k].clone()
        }
    }
    out
}
struct Port;
fn run(raw: String, f: fn(V) -> Res, lnurl: bool) -> String {
    let result = serde_json::from_str(&raw)
        .map_err(|_| "Invalid JSON")
        .and_then(f);
    let (status, body) = match result {
        Ok(x) => (200, x),
        Err(reason) if lnurl => (200, json!({"status":"ERROR","reason":reason})),
        Err(reason) => (400, json!({"detail":reason})),
    };
    json!({"status":status,"headers":{"cache-control":"private, no-store"},"body":body}).to_string()
}
impl Guest for Port {
    fn device_poll(s: String) -> String {
        run(s, poll, false)
    }
    fn manage(s: String) -> String {
        run(s, manage, false)
    }
    fn dashboard(s: String) -> String {
        run(s, dashboard, false)
    }
    fn show(s: String) -> String {
        run(s, show, false)
    }
    fn submit(s: String) -> String {
        run(s, submit, false)
    }
    fn receipt(s: String) -> String {
        run(s, receipt, false)
    }
    fn quote(s: String) -> String {
        run(s, quote, true)
    }
    fn callback(s: String) -> String {
        run(s, callback, true)
    }
    fn settle(s: String) -> String {
        run(s, settle, false)
    }
}
export!(Port);
#[test]
fn public_data_omits_keys() {
    let row = json!({"title":"shop","secret":"redact","k1":"redact","wallet":"redact","access":"redact","privateKey":"redact"});
    assert_eq!(public(&row), json!({"title":"shop"}));
}
#[test]
fn rejects_bad_amounts() {
    for x in [
        json!({"n":-1}),
        json!({"n":0}),
        json!({"n":"NaN"}),
        json!({"n":101}),
    ] {
        assert!(bounded(&x, "n", 100).is_err())
    }
    assert_eq!(bounded(&json!({"n":"100"}), "n", 100), Ok(100));
}

use lnbits::extension::{utils_currencies as fx, utils_lightning as lightning};
const MAX_DURATION: u64 = 3_600_000;
const TTL: u64 = 60;
fn configure(e: &mut V, v: &V) -> Res<()> {
    if field(e, "title")?.len() > 150 || text(e, "description").len() > 1000 {
        return Err("Title or description too long");
    }
    if !text(v, "password").is_empty() {
        return Err("Use the activation password editor");
    }
    let c = field(v, "currency")?.to_ascii_uppercase();
    if c.len() != 3 || !c.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err("Use SAT or a three-letter currency code");
    }
    e["switches"] = json!(switches(v, &c)?);
    e["currency"] = json!(c);
    e["disposable"] = json!(v["disposable"] != false);
    if v["removePassword"] == true {
        e["passwordHash"] = V::Null;
        e["salt"] = V::Null;
    } else if let Some(hash) = v["passwordHash"].as_str() {
        let salt = field(v, "salt")?;
        if !hex32(hash) || !hex32(salt) {
            return Err("Invalid password digest");
        }
        e["passwordHash"] = json!(hash);
        e["salt"] = json!(salt);
    }
    e["protected"] = json!(e["passwordHash"].is_string());
    invalidate(e);
    Ok(())
}
fn switches(v: &V, c: &str) -> Res<Vec<V>> {
    let pins = v["switches"]
        .as_array()
        .ok_or("Configure at least one switch")?;
    if !(1..=32).contains(&pins.len()) {
        return Err("Configure 1 to 32 switches");
    }
    let mut list = Vec::<V>::new();
    for p in pins {
        let pin = p["pin"]
            .as_u64()
            .filter(|n| *n <= 255)
            .ok_or("Invalid pin")?;
        if list.iter().any(|s| s["pin"] == pin) {
            return Err("Duplicate pin");
        }
        let amount = p["amount"]
            .as_f64()
            .filter(|n| *n > 0.0 && *n <= 1e9 && (c != "SAT" || n.fract() == 0.0))
            .ok_or("Invalid price")?;
        let duration = bounded(p, "duration", MAX_DURATION)?;
        list.push(json!({"label":text(p,"label").chars().take(80).collect::<String>(),"pin":pin,"duration":duration,"amount":amount,"variable":p["variable"]==true,"comment":p["comment"]==true}));
    }
    Ok(list)
}
fn selected<'a>(e: &'a V, v: &V) -> Res<&'a V> {
    let pin = v["pin"]
        .as_u64()
        .or_else(|| text(v, "pin").parse().ok())
        .ok_or("Select a pin")?;
    e["switches"]
        .as_array()
        .and_then(|list| list.iter().find(|p| p["pin"] == pin))
        .ok_or("Unknown pin")
}
fn price(e: &V, p: &V) -> Res<u64> {
    let amount = p["amount"].as_f64().ok_or("Invalid price")?;
    let sats = if e["currency"] == "SAT" {
        amount as u64
    } else {
        fx::fiat_to_sats(&fx::Conversion {
            currency: field(e, "currency")?.into(),
            amount,
        })
        .amount_sat
    };
    if !(1..=1_000_000_000).contains(&sats) {
        return Err("Invalid conversion");
    }
    Ok(sats)
}
fn max_price(p: &V, base: u64) -> u64 {
    if p["variable"] == true {
        (base * 100).min(base * MAX_DURATION / num(p, "duration"))
    } else {
        base
    }
}
fn pulse(p: &V, base: u64, sats: u64) -> Res<u64> {
    if base == 0 || sats < base || sats > max_price(p, base) {
        return Err("Incorrect amount");
    }
    Ok((num(p, "duration") * sats + base / 2) / base)
}
fn hex32(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn verify(token: &str, hash: &str) -> bool {
    hex32(token)
        && hex32(hash)
        && lightning::verify_preimage(&lightning::Verification {
            preimage: token.into(),
            payment_hash: hash.into(),
        })
        .valid
}
fn password(e: &V, v: &V) -> Res<()> {
    if e["protected"] == true && !verify(text(v, "proof"), text(e, "passwordHash")) {
        return Err("Invalid password");
    }
    Ok(())
}
fn online(e: &V, time: u64) -> bool {
    e["active"] == true && e["lastSeen"].is_number() && time.saturating_sub(num(e, "lastSeen")) < 30
}
// Every command is consumed before a poll response is returned. A lost
// response or a restart without acknowledgment must never repeat a pulse.
fn enqueue(e: &mut V, o: &mut V, time: u64) -> Res<()> {
    if e["revision"] != o["revision"]
        || !online(e, time)
        || time.saturating_sub(num(o, "created")) > 300
    {
        o["delivery"] = json!("blocked");
        return Ok(());
    }
    let queue = e["queue"].as_array_mut().ok_or("Missing queue")?;
    queue.retain(|c| num(c, "expires") > time);
    if queue.len() >= 32 {
        o["delivery"] = json!("queue full");
        return Ok(());
    }
    o["delivery"] = json!("queued");
    o["expires"] = json!(time + TTL);
    queue.push(json!({"id":o["id"],"expires":o["expires"]}));
    Ok(())
}
fn poll(v: V) -> Res {
    let key = field(&v, "id")?;
    let seq = bounded(&v, "sequence", 9_007_199_254_740_991)?;
    tx(|t| {
        let mut e = get(E, key, Some(t))?;
        if e["active"] != true
            || !verify(text(&v, "token"), text(&e, "deviceHash"))
            || seq <= num(&e, "sequence")
        {
            return Err("Unauthorized or stale device request");
        }
        let time = now();
        e["sequence"] = json!(seq);
        e["lastSeen"] = json!(time);
        if let Some(ack) = v["ack"].as_str() {
            let mut o = get(O, ack, Some(t))?;
            if o["parent"] != key || o["revision"] != e["revision"] || o["delivery"] != "claimed" {
                return Err("Unknown acknowledgment");
            }
            o["delivery"] = json!("confirmed");
            put(O, &o, Some(t))?;
        }
        let mut response = json!({"sequence":seq,"command":null});
        let queue = e["queue"].as_array_mut().ok_or("Missing queue")?;
        queue.retain(|c| num(c, "expires") > time);
        if !queue.is_empty() {
            let next = queue.remove(0);
            let mut o = get(O, field(&next, "id")?, Some(t))?;
            if o["parent"] != key
                || o["revision"] != e["revision"]
                || o["delivery"] != "queued"
                || !matches!(text(&o, "status"), "paid" | "manual")
            {
                return Err("Invalid command");
            }
            o["delivery"] = json!("claimed");
            put(O, &o, Some(t))?;
            response["command"] = json!({"id":o["id"],"pin":o["details"]["pin"],"duration":o["details"]["duration"],"comment":o["details"]["comment"],"expires":o["expires"]});
        }
        put(E, &e, Some(t))?;
        Ok(response)
    })
}
fn trigger(v: &V) -> Res {
    tx(|t| {
        let mut e = get(E, field(v, "id")?, Some(t))?;
        ensure_current(&e, v)?;
        if field(v, "trigger")? != text(&e, "trigger") {
            return Err("Trigger already used");
        }
        let p = selected(&e, v)?;
        let time = now();
        let mut o = json!({"id":id(),"revision":e["revision"],"created":time,"parent":e["id"],"wallet":e["wallet"],"details":{"pin":p["pin"],"duration":p["duration"]},"status":"manual"});
        enqueue(&mut e, &mut o, time)?;
        if o["delivery"] != "queued" {
            return Err("Device offline or queue full");
        }
        e["trigger"] = json!(id());
        put(O, &o, Some(t))?;
        put(E, &e, Some(t))?;
        Ok(o)
    })
}
fn delivery(o: &V) -> V {
    if o["delivery"] == "queued" && num(o, "expires") <= now() {
        json!("expired")
    } else {
        o["delivery"].clone()
    }
}
#[test]
fn scales_duration() {
    let p = json!({"variable":true,"duration":250,"pin":7});
    assert_eq!(pulse(&p, 10, 20), Ok(500));
    assert!(pulse(&p, 10, 1001).is_err());
    let p = json!({"variable":false,"duration":250});
    assert_eq!(pulse(&p, 10, 10), Ok(250));
    assert!(pulse(&p, 10, 20).is_err());
    let p = json!({"variable":true,"duration":MAX_DURATION});
    assert_eq!(max_price(&p, 10), 10);
}
#[test]
fn valid_switches_are_unique() {
    let pin = json!({"amount":0.50,"duration":100,"pin":0});
    assert!(switches(&json!({"switches":[pin]}), "USD").is_ok());
    assert!(switches(&json!({"switches":[pin]}), "SAT").is_err());
    assert!(switches(&json!({"switches":[pin,pin]}), "USD").is_err());
}
#[test]
fn no_delayed_or_revoked_pulses() {
    let mut e = json!({"active":true,"lastSeen":100,"revision":"a","queue":[]});
    let mut o = json!({"created":100,"revision":"a","id":"one"});
    enqueue(&mut e, &mut o, 101).unwrap();
    assert_eq!(o["delivery"], "queued");
    enqueue(&mut e, &mut o, 145).unwrap();
    assert_eq!(o["delivery"], "blocked");
    e["revision"] = json!("b");
    enqueue(&mut e, &mut o, 101).unwrap();
    assert_eq!(o["delivery"], "blocked");
    e["lastSeen"] = json!(501);
    e["revision"] = json!("a");
    enqueue(&mut e, &mut o, 501).unwrap();
    assert_eq!(o["delivery"], "blocked");
}
fn order(e: &V, amount: u64, details: V) -> Res {
    if amount == 0 || amount > 2_100_000_000_000_000 {
        return Err("Invalid invoice amount");
    }
    let mut o = json!({"id":id(),"parent":e["id"],"wallet":e["wallet"],"provider":text(e,"provider"),"amount":amount,"msat":amount*1000,"created":now(),"status":"issuing","details":details});
    o["revision"] = e["revision"].clone();
    put(O, &o, None)?;
    let source_id = field(&o, "id")?.to_owned();
    let memo = field(e, "title")?.to_owned();
    let (hash, pr, msat) = {
        let meta = json!([["text/plain", memo]]).to_string();
        let inv = h::create_invoice_public(&h::InvoicePublicRequest {
            source_id: source_id.clone(),
            amount: amount as f64,
            currency: "sat".into(),
            memo,
            extra: vec![],
            description_hash: None,
            unhashed_description: Some(
                meta.as_bytes().iter().map(|b| format!("{b:02x}")).collect(),
            ),
            expiry: Some(300),
        });
        (inv.payment_hash, inv.payment_request, amount * 1000)
    };
    if hash.is_empty() || pr.is_empty() || msat == 0 {
        return Err("Invoice binding unavailable");
    }
    o["hash"] = json!(hash);
    o["pr"] = json!(pr);
    o["msat"] = json!(msat);
    o["status"] = json!("pending");
    change(O, &source_id, |r| {
        if r["status"] != "issuing" {
            return Err("Invoice changed");
        }
        *r = o.clone();
        Ok(())
    })?;
    Ok(
        json!({"id":source_id,"pr":pr,"amount":amount,"routes":[],"disposable":e["disposable"],"successAction":{"tag":"url","description":"View receipt","url":format!("{}/ext/{APP}/r/{source_id}",text(e,"origin"))}}),
    )
}
fn matches(o: &V, event: &V) -> bool {
    event["status"] == "success"
        && event["pending"] == false
        && event["extension"] == APP
        && event["walletId"] == o["wallet"]
        && event["paymentHash"] == o["hash"]
        && event["amount"] == o["msat"]
        && event["extra"]["source_id"] == o["id"]
        && num(o, "msat") > 0
        && !text(o, "hash").is_empty()
}
fn settle(event: V) -> Res {
    let key = field(&event["extra"], "source_id")?;
    let o = get(O, key, None)?;
    if !matches(&o, &event) {
        return Err("Unrelated payment");
    }
    fulfill(key)?;
    Ok(json!({"ok":true}))
}
fn fulfill(key: &str) -> Res<()> {
    tx(|t| {
        let mut o = get(O, key, Some(t))?;
        if o["status"] == "failed" {
            o["status"] = json!("paid");
            o["delivery"] = json!("late payment blocked");
            return put(O, &o, Some(t));
        }
        if o["status"] != "pending" {
            return Ok(());
        }
        let mut e = get(E, field(&o, "parent")?, Some(t))?;
        o["status"] = json!("paid");
        o["settled"] = json!(now());
        enqueue(&mut e, &mut o, now())?;
        put(E, &e, Some(t))?;
        put(O, &o, Some(t))?;
        Ok(())
    })
}
fn receipt(v: V) -> Res {
    let key = field(&v, "id")?;
    let mut o = get(O, key, None)?;
    if o["status"] == "pending" && text(&o, "provider").is_empty() {
        let s = h::invoice_status(&h::InvoiceStatusRequest {
            payment_hash: field(&o, "hash")?.into(),
            source_id: key.into(),
        });
        if s.paid
            && !s.failed
            && !s.pending
            && i128::from(s.amount_msat) == i128::from(num(&o, "msat"))
        {
            fulfill(key)?;
            o = get(O, key, None)?;
        } else if s.failed && !s.pending && !s.paid {
            o = change(O, key, |current| {
                if current["status"] == "pending" {
                    current["status"] = json!("failed");
                }
                Ok(())
            })?;
        }
    }
    let mut out = json!({"status":o["status"],"amount":o["amount"]});
    if o["status"] == "pending" {
        out["pr"] = o["pr"].clone();
    }
    if o["status"] == "paid" {
        out["delivery"] = delivery(&o);
    }
    Ok(out)
}
#[test]
fn settlement_is_bound_to_the_invoice() {
    let o = json!({"wallet":"w","hash":"h","id":"a","msat":1000});
    let v = json!({"walletId":"w","paymentHash":"h","extension":APP,"status":"success","amount":1000,"pending":false,"extra":{"source_id":"a"}});
    assert!(matches(&o, &v));
    for k in [
        "walletId",
        "paymentHash",
        "extension",
        "status",
        "amount",
        "pending",
        "extra",
    ] {
        let mut bad = v.clone();
        bad[k] = V::Null;
        assert!(!matches(&o, &bad))
    }
}

fn quote(v: V) -> Res {
    let e = active(field(&v, "id")?)?;
    if e["protected"] == true {
        return Err("Use password-protected web checkout");
    }
    let p = selected(&e, &v)?;
    let min = price(&e, p)?;
    Ok(
        json!({"tag":"payRequest","callback":format!("{}/api/v1/ext/{APP}/callback/{}?pin={}",text(&e,"origin"),text(&e,"id"),p["pin"]),"metadata":json!([["text/plain",e["title"]]]).to_string(),"minSendable":min*1000,"maxSendable":max_price(p,min)*1000,"commentAllowed":if p["comment"]==true {255}else{0}}),
    )
}
fn callback(mut v: V) -> Res {
    let amount = bounded(&v, "amount", 2_100_000_000_000_000)?;
    if !amount.is_multiple_of(1000) {
        return Err("Use whole satoshis");
    }
    v["sats"] = json!(amount / 1000);
    v["proof"] = V::Null;
    submit(v)
}
fn submit(v: V) -> Res {
    let e = active(field(&v, "id")?)?;
    password(&e, &v)?;
    if !online(&e, now()) {
        return Err("Device offline");
    }
    let p = selected(&e, &v)?;
    let min = price(&e, p)?;
    let n = if v["sats"].is_null() {
        min
    } else {
        bounded(&v, "sats", max_price(p, min))?
    };
    let duration = pulse(p, min, n)?;
    let comment = text(&v, "comment");
    if !comment.is_empty()
        && (p["comment"] != true
            || comment.chars().count() > 255
            || comment.chars().any(char::is_control))
    {
        return Err("Invalid comment");
    }
    order(
        &e,
        n,
        json!({"minimum":min,"pin":p["pin"],"duration":duration,"comment":comment}),
    )
}
fn show(v: V) -> Res {
    let e = active(field(&v, "id")?)?;
    let mut out = public(&e);
    out["online"] = json!(online(&e, now()));
    if !v["pin"].is_null() {
        let p = selected(&e, &v)?;
        let min = price(&e, p)?;
        out["minimum"] = json!(min);
        out["maximum"] = json!(max_price(p, min));
    }
    Ok(out)
}
