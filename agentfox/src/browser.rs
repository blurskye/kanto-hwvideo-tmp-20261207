//! Long-lived AgentFox Firefox sessions over inherited WebDriver BiDi pipes.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde_json::{json, Map, Value};
use sha1::{Digest, Sha1};
use tokio::sync::{oneshot, Mutex, Semaphore};
use url::Url;

use crate::bidi::{
    internal_target, secure_output, secure_screenshot, substitute_active_context, BidiConnection,
    EngineTransport, LaunchCause, LaunchError, LaunchSteps, PersistentBidi, RenderMode,
    INTERNAL_SANDBOX,
};
use crate::capabilities::{
    json_i64, json_u64, NativeDispatchPlan, NativeRoute, PreparedNativeInvocation,
};
use crate::errors::{bad_request, conflict, internal, not_found, unsupported, DaemonError};
use crate::events::EventLedger;
use crate::page::{glob_match, required_str, uuid4, SNAPSHOT_SCRIPT};
use crate::scroll::ScrollBackend;
use crate::url_tools::normalize_url;

const MAX_SCREENSHOT_BYTES: usize = 16 * 1024 * 1024;
const MAX_PDF_BYTES: usize = 64 * 1024 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 2 * 1024 * 1024;
const MAX_CONTEXTS: usize = 256;
const MAX_PROMPT_EVENTS: usize = 64;
const MAX_JOURNAL_RESULT_BYTES: usize = 8 * 1024 * 1024;
const MAX_NETWORK_COLLECTOR_BYTES: usize = 32 * 1024 * 1024;
const MAX_DEEP_DOM_NODES: usize = 2_000;
const MAX_DEEP_DOM_DEPTH: u8 = 32;
const MAX_DEEP_INSPECT_BYTES: usize = 8 * 1024 * 1024;
const MAX_LIFECYCLE_TASKS: usize = 64;
const MAX_SESSIONS: usize = 32;
const MAX_SESSIONS_PER_OWNER: usize = 8;
pub(crate) const LOCAL_SESSION_OWNER: &str = "local";

const DOM_MUTATION_SCRIPT: &str = r#"
(channel) => {
  const key = Symbol.for('agentfox.mutationJournal');
  if (Object.hasOwn(globalThis, key)) return;
  const pending = {addedNodes: 0, removedNodes: 0, attributes: 0, statusUrls: new Set(), unscannedNodes: 0};
  let timer = null;
  const statusUrl = value => {

    try {
      const url = new URL(value, location.href);
      if (url.origin !== location.origin || !/\/status\/\d+/.test(url.pathname)) return;
      if (pending.statusUrls.size < 32) pending.statusUrls.add(url.href);
      else if (!pending.statusUrls.has(url.href)) pending.unscannedNodes++;
    } catch {}
  };
  const inspect = node => {
    if (!(node instanceof Element)) return;
    if (node.matches('a[href]')) statusUrl(node.href);
    const links = node.querySelectorAll('a[href*="/status/"]');
    const checked = Math.min(links.length, 32 - pending.statusUrls.size);
    for (let i = 0; i < checked; i++) statusUrl(links[i].href);
    pending.unscannedNodes += links.length - checked;
  };
  const flush = () => {
    timer = null;
    channel({
      origin: location.origin,
      url: location.href,
      addedNodes: pending.addedNodes,
      removedNodes: pending.removedNodes,
      attributes: pending.attributes,
      statusUrls: [...pending.statusUrls],
      unscannedNodes: pending.unscannedNodes,
    });
    pending.addedNodes = pending.removedNodes = pending.attributes = 0;
    pending.statusUrls.clear();
    pending.unscannedNodes = 0;
  };
  const observer = new MutationObserver(records => {
    let scanBudget = 32;
    for (const record of records) {
      if (record.type === 'attributes') {
        pending.attributes++;
        if (scanBudget > 0) { scanBudget--; inspect(record.target); }
        else pending.unscannedNodes++;
      } else {
        pending.addedNodes += record.addedNodes.length;
        pending.removedNodes += record.removedNodes.length;
        const inspected = Math.min(record.addedNodes.length, scanBudget);
        for (let i = 0; i < inspected; i++) inspect(record.addedNodes[i]);
        scanBudget -= inspected;
        pending.unscannedNodes += record.addedNodes.length - inspected;
      }
    }
    if (!timer) timer = setTimeout(flush, 100);
  });
  observer.observe(document, {subtree: true, childList: true, attributes: true, attributeFilter: ['href']});
  Object.defineProperty(globalThis, key, {value: observer});
}
"#;

type SessionKey = (String, String);

#[cfg(all(test, target_os = "linux"))]
struct ScriptedBlock {
    method: String,
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) struct ScriptedBidi {
    steps: StdMutex<VecDeque<(String, Result<Value, String>)>>,
    block_on: StdMutex<Option<ScriptedBlock>>,
}

#[cfg(all(test, target_os = "linux"))]
impl ScriptedBidi {
    pub(crate) fn new(
        steps: impl IntoIterator<Item = (&'static str, Result<Value, &'static str>)>,
    ) -> Arc<Self> {
        Arc::new(Self {
            steps: StdMutex::new(
                steps
                    .into_iter()
                    .map(|(method, result)| (method.into(), result.map_err(str::to_string)))
                    .collect(),
            ),
            block_on: StdMutex::new(None),
        })
    }

    pub(crate) fn blocking(
        steps: impl IntoIterator<Item = (&'static str, Result<Value, &'static str>)>,
        method: &str,
    ) -> (
        Arc<Self>,
        Arc<tokio::sync::Notify>,
        Arc<tokio::sync::Notify>,
    ) {
        let script = Self::new(steps);
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        *script
            .block_on
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(ScriptedBlock {
            method: method.into(),
            started: started.clone(),
            release: release.clone(),
        });
        (script, started, release)
    }

    async fn call(&self, method: &str) -> Result<Value, String> {
        let block = self
            .block_on
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .as_ref()
            .filter(|block| block.method == method)
            .map(|block| (block.started.clone(), block.release.clone()));
        if let Some((started, release)) = block {
            started.notify_one();
            release.notified().await;
            self.block_on
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .take();
        }
        let (expected, result) = self
            .steps
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected scripted BiDi call {method}"));
        assert_eq!(method, expected, "scripted BiDi call order");
        result
    }

    pub(crate) fn assert_finished(&self) {
        assert!(
            self.steps
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .is_empty(),
            "scripted BiDi calls remain"
        );
    }
}

fn command_must_complete(command: &str, payload: &Value) -> bool {
    matches!(
        (
            command,
            payload
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or_default()
        ),
        (
            "network" | "console" | "errors" | "download" | "downloads",
            "start" | "stop" | "clear"
        ) | ("network", "adblock")
    ) || matches!(command, "tab-new" | "tab-switch" | "tab-close")
        || (command == "tab-resource"
            && matches!(payload["action"].as_str(), Some("discard" | "restore")))
}

fn canonical_default(command: &str, field: &str) -> u64 {
    crate::capabilities::native_default_u64(command, field)
        .expect("canonical integer default used by native handler")
}

fn canonical_maximum(command: &str, field: &str) -> u64 {
    crate::capabilities::native_maximum_u64(command, field)
        .expect("canonical integer maximum used by native handler")
}

fn canonical_string_default(command: &str, payload: &Value, field: &str) -> String {
    crate::capabilities::native_effective_default(command, payload, field)
        .and_then(|value| value.as_str().map(str::to_string))
        .expect("canonical string default used by native handler")
}

fn canonical_array_default(command: &str, payload: &Value, field: &str) -> Value {
    let value = crate::capabilities::native_effective_default(command, payload, field)
        .expect("canonical array default used by native handler");
    assert!(value.is_array(), "canonical default must be an array");
    value
}

fn network_body_limit() -> usize {
    usize::try_from(canonical_maximum("network", "max_body_bytes"))
        .expect("canonical network body maximum fits usize")
}

fn network_stream_limit() -> usize {
    usize::try_from(canonical_maximum("network", "max_stream_payload_bytes"))
        .expect("canonical stream maximum fits usize")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SetPlan {
    Viewport,
    Geolocation,
    Offline,
    Headers,
}

fn plan_set(payload: &Value) -> Result<SetPlan, DaemonError> {
    match required_str(payload, "kind")?.as_str() {
        "viewport" => Ok(SetPlan::Viewport),
        "geo" => Ok(SetPlan::Geolocation),
        "offline" => Ok(SetPlan::Offline),
        "headers" => Ok(SetPlan::Headers),
        kind => Err(bad_request(format!("Unknown set option: {kind}"))),
    }
}

fn dom_text_field(action: &str) -> Option<&'static str> {
    match action {
        "set-html" => Some("html"),
        "set-text" | "set-value" => Some("value"),
        _ => None,
    }
}

const BROWSER_HTTP_FUNCTION: &str = r#"
async options => {
  const started = performance.now();
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(new DOMException('AgentFox HTTP timeout', 'TimeoutError')), options.timeoutMs);
  try {
    if (options.startDelayMs > 0) await new Promise(resolve => setTimeout(resolve, options.startDelayMs));
    const headers = new Headers(options.headers);
    let body;
    if (options.bodyBase64 !== null) {
      const raw = atob(options.bodyBase64), bytes = new Uint8Array(raw.length);
      for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
      body = bytes;
    } else if (options.bodyText !== null) body = options.bodyText;
    const response = await fetch(options.url, {
      body, cache: options.cache, credentials: options.credentials, headers,
      method: options.method, redirect: options.redirect, signal: controller.signal,
    });
    const chunks = []; let capturedBytes = 0, observedBytes = 0, complete = true;
    const responseStarted = performance.now();
    if (response.body && options.method !== 'HEAD') {
      const reader = response.body.getReader();
      while (true) {
        const {done, value} = await reader.read();
        if (done) break;
        observedBytes += value.byteLength;
        if (options.throughputBytesPerSecond > 0) {
          const targetMs = observedBytes * 1000 / options.throughputBytesPerSecond;
          const waitMs = targetMs - (performance.now() - responseStarted);
          if (waitMs > 0) await new Promise(resolve => setTimeout(resolve, waitMs));
        }
        if (capturedBytes < options.maxResponseBytes) {
          const take = value.slice(0, options.maxResponseBytes - capturedBytes);
          chunks.push(take); capturedBytes += take.byteLength;
        }
        if (observedBytes > options.maxResponseBytes) {
          complete = false; await reader.cancel('AgentFox response bound reached'); break;
        }
      }
    }
    const bytes = new Uint8Array(capturedBytes); let offset = 0;
    for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.byteLength; }
    let raw = '';
    for (let i = 0; i < bytes.length; i += 32768) raw += String.fromCharCode(...bytes.subarray(i, i + 32768));
    return {
      body: {base64: btoa(raw), capturedBytes, complete, observedBytes, truncated: !complete},
      durationMs: performance.now() - started,
      headers: [...response.headers].map(([name, value]) => ({name, value})),
      ok: response.ok, redirected: response.redirected, status: response.status,
      statusText: response.statusText, type: response.type, url: response.url,
    };
  } catch (error) {
    return {durationMs: performance.now() - started, fetchError: {message: String(error.message || error), name: error.name || 'Error'}};
  } finally { clearTimeout(timer); }
}
"#;

const DEEP_STORAGE_SCRIPT: &str = r#"
async options => {
  const result = {support:{}, quota:null, persisted:null, indexedDB:[], caches:[], serviceWorkers:[], opfs:null};
  let recordsLeft=options.maxRecords, entriesLeft=options.maxEntries, bytesLeft=options.maxBytes;
  // Page-owned buffers are opaque to sandbox typed arrays (Xrays forbid it) and
  // page built-ins fail instanceof, so encode via Blob+FileReader and type by tag.
  const encode = blob => new Promise((resolve,reject)=>{const reader=new FileReader();reader.onload=()=>{const url=String(reader.result);resolve(url.slice(url.indexOf(',')+1))};reader.onerror=()=>reject(reader.error);reader.readAsDataURL(blob)});
  const tagOf = value => Object.prototype.toString.call(value).slice(8,-1);
  const normalize = async (value, depth=0, seen=new WeakSet()) => {
    if(value===null||['string','number','boolean','undefined'].includes(typeof value)) return value===undefined?{$type:'undefined'}:value;
    if(typeof value==='bigint') return {$type:'bigint',value:String(value)};
    if(typeof value==='symbol'||typeof value==='function') return {$type:typeof value,value:String(value).slice(0,512)};
    if(depth>=6) return {$type:'truncated',reason:'depth'};
    if(typeof value==='object'){ if(seen.has(value))return {$type:'cycle'};seen.add(value); }
    const tag=tagOf(value);
    if(tag==='Date'){const time=Date.prototype.getTime.call(value);return {$type:'Date',value:Number.isNaN(time)?null:Date.prototype.toISOString.call(value)};}
    if(tag==='RegExp')return {$type:'RegExp',source:value.source,flags:value.flags};
    if(value instanceof Blob){ const item={$type:value instanceof File?'File':'Blob',size:value.size,type:value.type}; if(value instanceof File)Object.assign(item,{name:value.name,lastModified:value.lastModified}); if(options.includeSensitive&&options.includeBodies&&value.size<=options.maxItemBytes&&value.size<=bytesLeft){item.base64=await encode(value);bytesLeft-=value.size;} return item; }
    if(tag==='ArrayBuffer'||tag==='SharedArrayBuffer'||ArrayBuffer.isView(value)){const size=value.byteLength;const item={$type:tag,bytes:size};if(options.includeSensitive&&options.includeBodies&&size<=options.maxItemBytes&&size<=bytesLeft){item.base64=await encode(new Blob([value]));bytesLeft-=size;}return item;}
    if(tag==='Map'){const raw=[];Map.prototype.forEach.call(value,(v,k)=>{if(raw.length<64)raw.push([k,v])});const out=[];for(const [k,v] of raw)out.push([await normalize(k,depth+1,seen),await normalize(v,depth+1,seen)]);const size=Reflect.getOwnPropertyDescriptor(Map.prototype,'size').get.call(value);return {$type:'Map',value:out,truncated:size>64};}
    if(tag==='Set'){const raw=[];Set.prototype.forEach.call(value,v=>{if(raw.length<64)raw.push(v)});const out=[];for(const v of raw)out.push(await normalize(v,depth+1,seen));const size=Reflect.getOwnPropertyDescriptor(Set.prototype,'size').get.call(value);return {$type:'Set',value:out,truncated:size>64};}
    if(Array.isArray(value)){const out=[];for(const v of value.slice(0,64))out.push(await normalize(v,depth+1,seen));return out;}
    const out={};for(const key of Reflect.ownKeys(value).slice(0,64)){const name=typeof key==='symbol'?String(key):key;try{out[name]=await normalize(value[key],depth+1,seen)}catch(error){out[name]={$type:'error',message:String(error)}}}return out;
  };
  try{const estimate=await navigator.storage?.estimate?.();result.quota=estimate?{usage:estimate.usage??null,quota:estimate.quota??null,usageDetails:estimate.usageDetails??null}:null;result.persisted=await navigator.storage?.persisted?.()??null;}catch(error){result.quota={error:String(error)}}
  if(indexedDB.databases){result.support.indexedDB=true;try{for(const meta of (await indexedDB.databases()).slice(0,options.maxDatabases)){if(!meta.name)continue;const db=await new Promise((resolve,reject)=>{const r=indexedDB.open(meta.name);r.onsuccess=()=>resolve(r.result);r.onerror=()=>reject(r.error)});const item={name:db.name,version:db.version,stores:[]};for(const name of [...db.objectStoreNames].slice(0,options.maxStores)){const tx=db.transaction(name,'readonly'),store=tx.objectStore(name),info={name,keyPath:store.keyPath,autoIncrement:store.autoIncrement,indexes:[...store.indexNames].map(index=>{const i=store.index(index);return{name:i.name,keyPath:i.keyPath,unique:i.unique,multiEntry:i.multiEntry}}),count:await new Promise((resolve,reject)=>{const r=store.count();r.onsuccess=()=>resolve(r.result);r.onerror=()=>reject(r.error)}),records:[]};if(recordsLeft>0){const raw=[];await new Promise((resolve,reject)=>{const r=store.openCursor();r.onerror=()=>reject(r.error);r.onsuccess=()=>{const c=r.result;if(!c||recordsLeft<=0){resolve();return}raw.push({key:c.key,primaryKey:c.primaryKey,value:c.value});recordsLeft--;c.continue()}});for(const record of raw)info.records.push({key:await normalize(record.key),primaryKey:await normalize(record.primaryKey),value:options.includeSensitive?await normalize(record.value):'<redacted>'})}item.stores.push(info)}db.close();result.indexedDB.push(item)}}catch(error){result.indexedDB={error:String(error)}}}else{result.support.indexedDB=false;result.indexedDB={unsupported:'indexedDB.databases is unavailable'}}
  if(globalThis.caches){result.support.cacheStorage=true;try{for(const name of (await caches.keys()).slice(0,options.maxCaches)){const cache=await caches.open(name),requests=await cache.keys(),item={name,entries:[]};for(const request of requests){if(entriesLeft<=0)break;const response=await cache.match(request),entry={request:{url:request.url,method:request.method,headers:Object.fromEntries(request.headers)},response:response?{status:response.status,statusText:response.statusText,type:response.type,headers:Object.fromEntries(response.headers)}:null};if(response&&options.includeSensitive&&options.includeBodies){const blob=await response.clone().blob();if(blob.size<=options.maxItemBytes&&blob.size<=bytesLeft){entry.response.body={base64:await encode(blob),bytes:blob.size};bytesLeft-=blob.size}else entry.response.body={bytes:blob.size,truncated:true}}item.entries.push(entry);entriesLeft--}result.caches.push(item)}}catch(error){result.caches={error:String(error)}}}else{result.support.cacheStorage=false;result.caches={unsupported:'Cache Storage is unavailable'}}
  if(navigator.serviceWorker){result.support.serviceWorkers=true;try{for(const registration of (await navigator.serviceWorker.getRegistrations()).slice(0,options.maxWorkers)){const worker=value=>value?{scriptURL:value.scriptURL,state:value.state}:null;result.serviceWorkers.push({scope:registration.scope,active:worker(registration.active),waiting:worker(registration.waiting),installing:worker(registration.installing),updateViaCache:registration.updateViaCache})}}catch(error){result.serviceWorkers={error:String(error)}}}else{result.support.serviceWorkers=false;result.serviceWorkers={unsupported:'Service workers are unavailable'}}
  if(navigator.storage?.getDirectory){result.support.opfs=true;try{const root=await navigator.storage.getDirectory(),files=[];const walk=async(dir,path,depth)=>{if(depth>options.maxFileDepth)return;const entries=dir.entries();for(let step=await entries.next();!step.done;step=await entries.next()){const name=step.value[0],handle=step.value[1];if(files.length>=options.maxFiles)return;const item={path:[...path,name].join('/'),kind:handle.kind};if(handle.kind==='file'){const file=await handle.getFile();Object.assign(item,{size:file.size,type:file.type,lastModified:file.lastModified});if(options.includeSensitive&&options.includeBodies&&file.size<=options.maxItemBytes&&file.size<=bytesLeft){item.base64=await encode(file);bytesLeft-=file.size}}files.push(item);if(handle.kind==='directory')await walk(handle,[...path,name],depth+1)}};await walk(root,[],0);result.opfs={files,truncated:files.length>=options.maxFiles}}catch(error){result.opfs={error:String(error)}}}else{result.support.opfs=false;result.opfs={unsupported:'OPFS is unavailable'}}
  result.bounds={recordsRemaining:recordsLeft,entriesRemaining:entriesLeft,bodyBytesRemaining:bytesLeft};return result;
}
"#;

const DEEP_DETAILS_FUNCTION: &str = r#"
(...nodes)=>nodes.map(node=>{
 try{
 const adopted=root=>{const d=Object.getOwnPropertyDescriptor(root instanceof ShadowRoot?ShadowRoot.prototype:Document.prototype,'adoptedStyleSheets'),a=XPCNativeWrapper.unwrap(d.get.call(root.wrappedJSObject||root)),list=[];for(let i=0;i<Math.min(a.length,32);i++)list.push(XPCNativeWrapper(a[i]));return list};
 const sheets=root=>{try{return adopted(root).map((sheet,index)=>{let rules=[];try{const list=sheet.cssRules;for(let i=0;i<Math.min(list.length,128);i++)rules.push(list[i].cssText.slice(0,4096))}catch(error){rules=[`<unavailable:${error.name}>`]}return{index,rules,truncated:(sheet.cssRules?.length||0)>128}})}catch(error){return[{unavailable:String(error)}]}};
 if(node?.nodeType===11)return{adoptedStyleSheets:sheets(node),composedParent:'host',queryBoundary:true};
 if(!(node instanceof Element))return null;
 const r=node.getBoundingClientRect(),style=getComputedStyle(node),root=node.getRootNode(),center={x:r.left+r.width/2,y:r.top+r.height/2};
 const pseudo={};for(const name of ['::before','::after','::marker','::placeholder','::file-selector-button']){try{const value=getComputedStyle(node,name);pseudo[name]={content:value.content,display:value.display,color:value.color,font:value.font}}catch{}}
 const labelled=node.getAttribute('aria-labelledby'),described=node.getAttribute('aria-describedby');
 const textFor=ids=>(ids||'').split(/\s+/).filter(Boolean).map(id=>node.ownerDocument.getElementById(id)?.textContent||'').join(' ').replace(/\s+/g,' ').trim().slice(0,512);
 const implicit={A:'link',BUTTON:'button',SELECT:'combobox',TEXTAREA:'textbox',IMG:'img',SUMMARY:'button'}[node.tagName]||(node.tagName==='INPUT'?(node.type==='checkbox'?'checkbox':node.type==='radio'?'radio':node.type==='range'?'slider':'textbox'):null);
 const role=node.getAttribute('role')||implicit,name=node.getAttribute('aria-label')||textFor(labelled)||node.getAttribute('alt')||node.getAttribute('title')||node.getAttribute('placeholder')||node.textContent?.replace(/\s+/g,' ').trim().slice(0,512)||'';
 const hit=r.width>0&&r.height>0?[...node.ownerDocument.elementsFromPoint(center.x,center.y)].slice(0,16):[];
 let scroll=node.parentElement,scrollChain=[];while(scroll&&scrollChain.length<16){const s=getComputedStyle(scroll);if(/(auto|scroll|overlay)/.test(`${s.overflow}${s.overflowX}${s.overflowY}`))scrollChain.push({tag:scroll.localName,id:scroll.id||null,scrollLeft:scroll.scrollLeft,scrollTop:scroll.scrollTop,scrollWidth:scroll.scrollWidth,scrollHeight:scroll.scrollHeight});scroll=scroll.parentElement}
 const custom={};for(const key of [...style].filter(key=>key.startsWith('--')).slice(0,64))custom[key]=style.getPropertyValue(key);
 return{
  accessibility:{role,name,description:node.getAttribute('aria-description')||textFor(described),disabled:!!node.disabled||node.getAttribute('aria-disabled')==='true',checked:'checked'in node?!!node.checked:null,selected:'selected'in node?!!node.selected:null,expanded:node.getAttribute('aria-expanded'),pressed:node.getAttribute('aria-pressed'),required:!!node.required||node.getAttribute('aria-required')==='true',invalid:node.getAttribute('aria-invalid'),relations:{labelledBy:labelled,describedBy:described,controls:node.getAttribute('aria-controls'),owns:node.getAttribute('aria-owns')}},
  adoptedStyleSheets:(node===node.ownerDocument.documentElement||node.parentNode===root)?sheets(root):[],assignedSlotInfo:node.assignedSlot?{name:node.assignedSlot.name||'',localName:node.assignedSlot.localName}:null,
  box:{x:r.x,y:r.y,width:r.width,height:r.height,top:r.top,right:r.right,bottom:r.bottom,left:r.left},clientRects:[...node.getClientRects()].slice(0,8).map(v=>({x:v.x,y:v.y,width:v.width,height:v.height})),
  composedParent:node.assignedSlot?'slot':root instanceof ShadowRoot&&node.parentNode===root?'host':'domParent',
  customProperties:custom,focusable:!node.disabled&&node.tabIndex>=0,formState:{value:'value'in node?String(node.value).slice(0,4096):null,checked:'checked'in node?!!node.checked:null,selected:'selected'in node?!!node.selected:null},
  hitTest:{center,hit:hit.includes(node)||hit.some(item=>item===root.host),top:hit[0]?{tag:hit[0].localName,id:hit[0].id||null}:null},
  intersection:{viewport:r.bottom>0&&r.right>0&&r.top<innerHeight&&r.left<innerWidth},pseudo,queryBoundary:true,scrollChain,
  scroll:{left:node.scrollLeft,top:node.scrollTop,width:node.scrollWidth,height:node.scrollHeight,clientWidth:node.clientWidth,clientHeight:node.clientHeight},
  styles:{display:style.display,visibility:style.visibility,opacity:style.opacity,color:style.color,backgroundColor:style.backgroundColor,font:style.font,transform:style.transform,position:style.position,zIndex:style.zIndex,overflow:style.overflow,overflowX:style.overflowX,overflowY:style.overflowY,clip:style.clip,clipPath:style.clipPath,pointerEvents:style.pointerEvents},
  visible:r.width>0&&r.height>0&&style.display!=='none'&&style.visibility!=='hidden'&&Number(style.opacity)!==0
 };
 }catch(error){return{detailsUnavailable:String(error)}}
})
"#;

mod adblock;
pub use adblock::{FilterSource, MAX_FILTER_SOURCES};

pub struct BrowserSessionRegistry {
    browser: PathBuf,
    profile_root: PathBuf,
    /// Compiled filter lists: beside the profiles unless the host keeps them longer.
    adblock_cache: adblock::Cache,
    sessions: Mutex<HashMap<SessionKey, Arc<BrowserSession>>>,
    creation: Mutex<()>,
    pending_launches: Arc<StdMutex<HashMap<SessionKey, PendingLaunch>>>,
    launches: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// When a browser this registry starts must be up: an embedding host's
    /// start request sets it; the daemon and the command line have none.
    launch_deadline: Option<Instant>,
}

struct PendingLaunch {
    profile: PathBuf,
    cancelled: bool,
    // Dropped with the reservation; concurrent opens of the same session wait on it.
    done: tokio::sync::watch::Sender<()>,
}

struct LaunchReservation {
    pending: Arc<StdMutex<HashMap<SessionKey, PendingLaunch>>>,
    key: SessionKey,
}

impl Drop for LaunchReservation {
    fn drop(&mut self) {
        self.pending
            .lock()
            .expect("launch reservations")
            .remove(&self.key);
    }
}

struct BrowserSession {
    id: String,
    profile: PathBuf,
    account: Option<String>,
    network: crate::net::Config,
    launch_options: Value,
    adblock_cache: adblock::Cache,
    created_at: Instant,
    debug_context: StdMutex<Option<String>>,
    debug_connection: BidiConnection,
    // Access for shutdown without waiting for an in-flight command's state guard.
    browser: Weak<PersistentBidi>,
    events: Arc<EventLedger>,
    state: Mutex<BrowserState>,
    lifecycle: Arc<Semaphore>,
    lifecycle_tasks: Mutex<LifecycleTasks>,
    lifecycle_errors: Mutex<VecDeque<String>>,
    #[cfg(all(test, target_os = "linux"))]
    _test_pipe_peers: Option<(
        std::os::unix::net::UnixStream,
        std::os::unix::net::UnixStream,
    )>,
}

#[derive(Default)]
struct LifecycleTasks {
    closing: bool,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

pub(crate) struct BrowserState {
    browser: Option<Arc<PersistentBidi>>,
    #[cfg(all(test, target_os = "linux"))]
    scripted_bidi: Option<Arc<ScriptedBidi>>,
    active_context: String,
    active_frame: Option<String>,
    context_parent: HashMap<String, Option<String>>,
    context_top: HashMap<String, String>,
    context_frame_index: HashMap<String, usize>,
    labels: HashMap<String, String>,
    discarded_tabs: BTreeMap<String, DiscardedTab>,
    pages: HashMap<String, PageInputState>,
    prompts: HashMap<String, UserPrompt>,
    network: HashMap<String, NetworkCapture>,
    network_shaping: HashMap<String, NetworkShape>,
    console: HashMap<String, ConsoleCapture>,
    downloads: HashMap<String, DownloadCapture>,
    entropy: Entropy,
}

#[derive(Clone)]
struct DiscardedTab {
    context: String,
    label: Option<String>,
}

#[derive(Clone)]
struct ElementRef {
    selector: String,
    shared_id: Option<String>,
    fp: String,
}

#[derive(Default)]
struct PageInputState {
    refs: HashMap<String, ElementRef>,
    next_ref: usize,
    cursor: Option<(i64, i64)>,
    viewport: Option<(i64, i64)>,
    viewport_override: Option<Value>,
    url: Option<String>,
    navigation_epoch: u64,
}

#[derive(Clone)]
struct UserPrompt {
    context: String,
    kind: String,
    message: String,
    default_value: Option<String>,
}

struct NetworkCapture {
    subscription: Option<String>,
    unknown_subscription: bool,
    collector: Option<String>,
    unknown_collector: bool,
    streams: bool,
    journal: bool,
    poisoned: Option<String>,
    max_body_bytes: usize,
    retained_bodies: HashMap<String, Value>,
    retained_body_order: VecDeque<String>,
    retained_body_bytes: usize,
    bodies_dropped: u64,
}

#[derive(Clone)]
struct NetworkShape {
    latency_ms: u64,
    jitter_ms: u64,
    throughput_bytes_per_second: u64,
    loss_basis_points: u32,
    seed: u64,
    sequence: u64,
}

struct DownloadCapture {
    subscription: Option<String>,
    unknown_subscription: bool,
    behavior: bool,
    journal: bool,
    directory: PathBuf,
    poisoned: Option<String>,
}

struct ConsoleCapture {
    subscription: Option<String>,
    unknown_subscription: bool,
    worker: bool,
    journal: bool,
    poisoned: Option<String>,
}

struct DeepNodeHandle {
    graph_id: String,
    shared_id: String,
    fingerprint: String,
}

struct FlatContext {
    id: String,
    parent: Option<String>,
    frame_index: Option<usize>,
    top: String,
    url: String,
}

struct ElementPoint {
    x: i64,
    y: i64,
    checked: bool,
    disabled: bool,
    editable: bool,
    tag: String,
    input_type: String,
    viewport: (i64, i64),
}

struct Entropy(u64);

mod capture;
mod context;
mod diagnostics;
mod identity;
mod interaction;
mod observability;
mod page;
mod scroll_backend;
mod session;
mod storage;

fn json_to_bidi_local(value: &Value) -> Value {
    match value {
        Value::Null => json!({"type":"null"}),
        Value::Bool(value) => json!({"type":"boolean","value":value}),
        Value::Number(value) => json!({"type":"number","value":value}),
        Value::String(value) => json!({"type":"string","value":value}),
        Value::Array(values) => {
            json!({"type":"array","value":values.iter().map(json_to_bidi_local).collect::<Vec<_>>()})
        }
        Value::Object(object)
            if object.contains_key("handle")
                || object.contains_key("sharedId")
                || object.contains_key("type") =>
        {
            value.clone()
        }
        Value::Object(object) => {
            json!({"type":"object","value":object.iter().map(|(key,value)|json!([key,json_to_bidi_local(value)])).collect::<Vec<_>>()})
        }
    }
}

fn ensure_json_limit(value: &Value, max: usize, label: &str) -> Result<(), DaemonError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| internal(format!("encode {label}: {error}")))?
        .len();
    if bytes > max {
        return Err(bad_request(format!("{label} exceeds the {max}-byte bound")));
    }
    Ok(())
}

fn flatten_contexts(
    contexts: &[Value],
    parent: Option<&str>,
    top: Option<&str>,
    output: &mut Vec<FlatContext>,
) -> Result<(), DaemonError> {
    for (index, context) in contexts.iter().enumerate() {
        if output.len() >= MAX_CONTEXTS {
            return Err(internal("BiDi browsing-context tree exceeded 256 entries"));
        }
        let id = context
            .get("context")
            .and_then(Value::as_str)
            .ok_or_else(|| internal("BiDi browsing context has no id"))?;
        let owner = top.unwrap_or(id);
        output.push(FlatContext {
            id: id.to_string(),
            parent: parent.map(str::to_string),
            frame_index: parent.map(|_| index),
            top: owner.to_string(),
            url: context
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        });
        if let Some(children) = context.get("children").and_then(Value::as_array) {
            flatten_contexts(children, Some(id), Some(owner), output)?;
        }
    }
    Ok(())
}

fn element_property(selector: &str, property: &str) -> String {
    format!(
        "(() => {{ const e = document.querySelector({selector}); if (!e) throw new Error('selector did not match'); return e.{property}; }})()"
    )
}

fn humanize_limit() -> Result<Option<Duration>, DaemonError> {
    let value = match std::env::var("AGENTFOX_HUMANIZE") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => String::new(),
        Err(error) => return Err(bad_request(format!("AGENTFOX_HUMANIZE: {error}"))),
    };
    parse_humanize_limit(&value)
}

fn parse_humanize_limit(value: &str) -> Result<Option<Duration>, DaemonError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "false" | "off" => Ok(None),
        "" | "true" | "on" => Ok(Some(Duration::from_millis(1500))),
        value => {
            let seconds = value.parse::<f64>().map_err(|_| {
                bad_request("AGENTFOX_HUMANIZE must be 0, false, or a positive number")
            })?;
            if !seconds.is_finite() || seconds < 0.0 {
                return Err(bad_request(
                    "AGENTFOX_HUMANIZE must be 0, false, or a positive number",
                ));
            }
            Ok((seconds != 0.0).then(|| Duration::from_secs_f64(seconds.min(3.0))))
        }
    }
}

const POINTER_POLL_MS: u64 = 8;
const MAX_SCROLL_NOTCHES: u64 = 64;

impl Entropy {
    fn new() -> Self {
        let mut bytes = [0_u8; 8];
        let seeded = fs::File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut bytes))
            .is_ok();
        let seed = if seeded {
            u64::from_ne_bytes(bytes)
        } else {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64
                ^ u64::from(std::process::id())
        };
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut value = self.0;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.0 = value.max(1);
        value
    }

    fn range(&mut self, minimum: u64, maximum: u64) -> u64 {
        if maximum <= minimum {
            return minimum;
        }
        minimum + self.next() % (maximum - minimum)
    }

    fn skewed_delay(&mut self, base: u64, spread: u64) -> u64 {
        let roll = self.range(0, 100) as f64 / 100.0;
        base + (spread as f64 * roll.powi(2)).round() as u64
    }

    fn pointer_moves(
        &mut self,
        start: (i64, i64),
        end: (i64, i64),
        limit: Option<Duration>,
        viewport: Option<(i64, i64)>,
    ) -> Vec<Value> {
        let waypoint =
            |(x, y)| json!({"type":"pointerMove","x":x,"y":y,"duration":0,"origin":"viewport"});
        let Some(limit) = limit else {
            return vec![waypoint(end)];
        };
        if start == end {
            return vec![waypoint(end)];
        }

        let dx = end.0 as f64 - start.0 as f64;
        let dy = end.1 as f64 - start.1 as f64;
        let distance = dx.hypot(dy);
        let allowed = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
        // Logarithmic distance term (nominal target width: 24 px).
        let total = (52.0 + 40.0 * (1.0 + distance / 24.0).log2()) as u64;
        let total = (total + self.range(0, 35)).min(allowed);
        let steps = (total / POINTER_POLL_MS).max(1);
        let bend = (distance * self.range(5, 19) as f64 / 100.0).min(80.0);
        let bend = if self.next() & 1 == 0 { bend } else { -bend };
        let overshoot = if distance >= 32.0 {
            (distance * 0.035).min(self.range(5, 14) as f64)
        } else {
            0.0
        };
        let mut moves = Vec::new();
        for step in 1..=steps {
            let t = step as f64 / steps as f64;
            let progress = t * t * (3.0 - 2.0 * t);
            let advance = if step < steps && overshoot > 0.0 {
                // Ease toward a small overshoot, then converge on the target.
                let t = (t / 0.83).min(1.0);
                let correction = ((step as f64 / steps as f64 - 0.83) / 0.17).max(0.0);
                (distance + overshoot) * t * t * (3.0 - 2.0 * t) - overshoot * correction
            } else {
                distance * progress
            };
            let lateral = bend * 4.0 * progress * (1.0 - progress);
            let x = start.0 as f64 + (dx * advance - dy * lateral) / distance;
            let y = start.1 as f64 + (dy * advance + dx * lateral) / distance;
            let point = if step == steps {
                end
            } else {
                let (width, height) = viewport.unwrap_or((i64::MAX, i64::MAX));
                (
                    (x.round() as i64).clamp(0, width.saturating_sub(1).max(0)),
                    (y.round() as i64).clamp(0, height.saturating_sub(1).max(0)),
                )
            };
            if total >= POINTER_POLL_MS {
                moves.push(json!({"type":"pause","duration":POINTER_POLL_MS}));
            }
            moves.push(waypoint(point));
        }
        moves
    }

    fn wheel_notches(
        &mut self,
        (x, y): (i64, i64),
        (dx, dy): (i64, i64),
        count: u64,
        limit: Option<Duration>,
    ) -> Vec<Value> {
        let mut actions = Vec::new();
        for index in 0..count {
            if index > 0 {
                if let Some(limit) = limit {
                    let budget = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
                    let gap = self.range(32, 62).min(budget / (count - 1));
                    if gap > 0 {
                        actions.push(json!({"type":"pause","duration":gap}));
                    }
                }
            }
            actions.push(json!({
                "type":"scroll","origin":"viewport","x":x,"y":y,
                "deltaX":dx,"deltaY":dy,"duration":0,"agentfox:device":"mouse"
            }));
        }
        actions
    }

    fn wheel_ticks(
        &mut self,
        (x, y): (i64, i64),
        (dx, dy): (i64, i64),
        limit: Option<Duration>,
    ) -> Vec<Value> {
        let tick = |dx, dy| {
            json!({
                "type":"scroll","x":x,"y":y,"deltaX":dx,"deltaY":dy,"duration":0,"origin":"viewport"
            })
        };
        let Some(limit) = limit else {
            return vec![tick(dx, dy)];
        };
        let budget = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
        let distance = dx.unsigned_abs().max(dy.unsigned_abs());
        let count = distance.div_ceil(100).clamp(1, (budget / 20).clamp(1, 16));
        let count = i64::try_from(count).expect("at most 16 wheel ticks");
        let (mut left_x, mut left_y) = (dx, dy);
        let cadence = budget / count as u64;
        let mut ticks = Vec::new();
        for left in (1..=count).rev() {
            let (step_x, step_y) = (left_x / left, left_y / left);
            ticks.push(tick(step_x, step_y));
            left_x -= step_x;
            left_y -= step_y;
            if left > 1 {
                ticks.push(json!({"type":"pause","duration":self.range(19, 44).min(cadence)}));
            }
        }
        ticks
    }
}

fn key_tap(value: &str) -> Vec<Value> {
    vec![
        json!({"type":"keyDown","value":value}),
        json!({"type":"keyUp","value":value}),
    ]
}

fn webdriver_key(value: &str) -> String {
    match value.to_ascii_lowercase().as_str() {
        "backspace" => "\u{E003}",
        "tab" => "\u{E004}",
        "enter" | "return" => "\u{E007}",
        "shift" => "\u{E008}",
        "control" | "ctrl" => "\u{E009}",
        "alt" => "\u{E00A}",
        "escape" | "esc" => "\u{E00C}",
        "pageup" => "\u{E00E}",
        "pagedown" => "\u{E00F}",
        "end" => "\u{E010}",
        "home" => "\u{E011}",
        "arrowleft" | "left" => "\u{E012}",
        "arrowup" | "up" => "\u{E013}",
        "arrowright" | "right" => "\u{E014}",
        "arrowdown" | "down" => "\u{E015}",
        "delete" => "\u{E017}",
        "meta" | "command" => "\u{E03D}",
        "space" => " ",
        _ => return value.to_string(),
    }
    .to_string()
}

fn key_chord(value: &str) -> Result<Vec<Value>, DaemonError> {
    if value.chars().count() > 256 {
        return Err(bad_request("key chord is limited to 256 Unicode scalars"));
    }
    let values: Vec<String> = value
        .split('+')
        .filter(|part| !part.is_empty())
        .map(webdriver_key)
        .collect();
    if values.is_empty() {
        return Err(bad_request("key must be non-empty"));
    }
    if values.len() > 16 {
        return Err(bad_request("key chord is limited to 16 keys"));
    }
    let mut actions = Vec::with_capacity(values.len() * 2);
    for value in &values {
        actions.push(json!({"type":"keyDown","value":value}));
    }
    for value in values.iter().rev() {
        actions.push(json!({"type":"keyUp","value":value}));
    }
    Ok(actions)
}

fn mouse_button(value: &str) -> Result<u8, DaemonError> {
    match value {
        "left" => Ok(0),
        "middle" => Ok(1),
        "right" => Ok(2),
        _ => Err(bad_request("mouse button must be left, middle, or right")),
    }
}

pub(crate) fn prepare_private_directory(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if crate::sys::is_link(&metadata) || !metadata.is_dir() {
                return Err(format!(
                    "{} must be a directory, not a symlink",
                    path.display()
                ));
            }
            let owned = crate::sys::owned_by_me(path, &metadata)
                .map_err(|error| format!("inspect {}: {error}", path.display()))?;
            if !owned {
                return Err(format!("{} is not owned by this user", path.display()));
            }
            if let Some(mode) = crate::sys::mode(&metadata).filter(|mode| *mode != 0o700) {
                return Err(format!(
                    "{} has mode {mode:03o}; expected 700 for native profiles",
                    path.display()
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            crate::sys::create_private_dir(path, true)
                .map_err(|error| format!("create {}: {error}", path.display()))?;
        }
        Err(error) => return Err(format!("inspect {}: {error}", path.display())),
    }
    Ok(())
}

fn session_key(owner: &str, session_id: &str) -> SessionKey {
    (owner.to_string(), session_id.to_string())
}

fn owner_root(root: &Path, owner: &str) -> PathBuf {
    if owner == LOCAL_SESSION_OWNER {
        root.to_path_buf()
    } else {
        root.join("users").join(owner)
    }
}

fn profile_for_payload(
    root: &Path,
    owner: &str,
    session_id: &str,
    payload: &Value,
) -> Result<PathBuf, DaemonError> {
    if let Some(path) = payload
        .get("launch_options")
        .and_then(|value| value.get("user_data_dir"))
        .and_then(Value::as_str)
    {
        if owner != LOCAL_SESSION_OWNER {
            return Err(bad_request(
                "explicit profile paths are unavailable to remote MCP users",
            ));
        }
        return Ok(PathBuf::from(path));
    }
    if let Some(account) = payload
        .pointer("/launch_options/account")
        .and_then(Value::as_str)
    {
        crate::capabilities::validate_account_name(account).map_err(bad_request)?;
        return Ok(identity::account_root(root, owner).join(account));
    }
    let root = owner_root(root, owner);
    if owner != LOCAL_SESSION_OWNER {
        prepare_private_directory(&root).map_err(internal)?;
        let sessions = root.join("sessions");
        prepare_private_directory(&sessions).map_err(internal)?;
        return Ok(sessions.join(session_id));
    }
    Ok(root.join(session_id))
}

fn private_relative_path(root: &Path, value: &str) -> Result<PathBuf, DaemonError> {
    let relative = Path::new(value);
    if relative.as_os_str().is_empty()
        || relative.is_absolute()
        || relative.components().count() > 16
        || !relative
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
    {
        return Err(bad_request(
            "remote MCP file paths must be relative and contain no parent components",
        ));
    }
    let mut path = root.to_path_buf();
    let components: Vec<_> = relative.components().collect();
    for component in &components[..components.len().saturating_sub(1)] {
        path.push(component.as_os_str());
        prepare_private_directory(&path).map_err(internal)?;
    }
    path.push(
        components
            .last()
            .expect("non-empty relative path")
            .as_os_str(),
    );
    Ok(path)
}

fn scope_remote_invocation(
    profile_root: &Path,
    owner: &str,
    command: &str,
    invocation: &mut PreparedNativeInvocation,
) -> Result<(), DaemonError> {
    if owner == LOCAL_SESSION_OWNER {
        return Ok(());
    }
    if invocation.route == NativeRoute::RawBidi {
        return Err(bad_request("raw BiDi is unavailable to remote MCP users"));
    }
    if invocation
        .payload
        .get("url")
        .and_then(Value::as_str)
        .is_some_and(|url| url.trim_start().to_ascii_lowercase().starts_with("file:"))
    {
        return Err(bad_request("file URLs are unavailable to remote MCP users"));
    }
    if invocation
        .payload
        .get("launch_options")
        .and_then(|value| value.get("user_data_dir"))
        .is_some()
    {
        return Err(bad_request(
            "explicit profile paths are unavailable to remote MCP users",
        ));
    }

    if invocation.payload.pointer("/launch_options/vpn").is_some() {
        return Err(bad_request(
            "VPN host paths are only available to local trusted users",
        ));
    }

    let artifacts = owner_root(profile_root, owner).join("artifacts");
    prepare_private_directory(&artifacts).map_err(internal)?;
    let action = invocation
        .payload
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let fields: &[&str] = match (invocation.route, action) {
        (NativeRoute::Screenshot | NativeRoute::Pdf, _) => &["path"],
        (NativeRoute::PackedCapture, _) => &["path", "frame_dir", "manifest_path", "output_dir"],
        (NativeRoute::Cookies | NativeRoute::Network | NativeRoute::Console, "export") => &["path"],
        (NativeRoute::Download, "start") => &["path"],
        (NativeRoute::Debug, "heap-export") => &["path"],
        _ => &[],
    };
    for field in fields {
        let Some(value) = invocation.payload.get(*field).and_then(Value::as_str) else {
            continue;
        };
        let scoped = private_relative_path(&artifacts, value)?;
        invocation.payload[*field] = json!(scoped);
    }

    if command == "upload"
        || (command == "dom"
            && invocation.payload.get("action").and_then(Value::as_str) == Some("upload"))
    {
        let files = invocation
            .payload
            .get("files")
            .and_then(Value::as_array)
            .ok_or_else(|| bad_request("files must be a list of relative paths"))?;
        let mut scoped = Vec::with_capacity(files.len());
        for value in files {
            let value = value
                .as_str()
                .ok_or_else(|| bad_request("files must be a list of relative paths"))?;
            let path = private_relative_path(&artifacts, value)?;
            let canonical = fs::canonicalize(&path)
                .map_err(|error| bad_request(format!("cannot read {value}: {error}")))?;
            let canonical_root = fs::canonicalize(&artifacts)
                .map_err(|error| internal(format!("resolve user artifact directory: {error}")))?;
            if !canonical.starts_with(canonical_root) || !canonical.is_file() {
                return Err(bad_request(
                    "upload path escaped the user artifact directory",
                ));
            }
            scoped.push(json!(canonical));
        }
        invocation.payload["files"] = Value::Array(scoped);
    }
    Ok(())
}

fn link_frame_reports(reports: &mut [Value], frame_indexes: &HashMap<String, usize>) {
    fn frames(node: &Value, out: &mut Vec<(String, Option<String>)>) {
        let Some(object) = node.as_object() else {
            return;
        };
        if matches!(
            object.get("localName").and_then(Value::as_str),
            Some("iframe" | "frame")
        ) {
            if let Some(id) = object.get("id").and_then(Value::as_str) {
                out.push((
                    id.into(),
                    object
                        .get("ref")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                ));
            }
        }
        for child in object
            .get("children")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            frames(child, out)
        }
        if let Some(shadow) = object.get("shadowRoot") {
            frames(shadow, out)
        }
    }
    fn set_context(node: &mut Value, id: &str, context: &str) {
        let Some(object) = node.as_object_mut() else {
            return;
        };
        if object.get("id").and_then(Value::as_str) == Some(id) {
            object.insert("frameContext".into(), json!(context));
            return;
        }
        if let Some(children) = object.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                set_context(child, id, context)
            }
        }
        if let Some(shadow) = object.get_mut("shadowRoot") {
            set_context(shadow, id, context)
        }
    }
    let mut parent_frames = HashMap::new();
    for report in reports.iter() {
        if let (Some(context), Some(tree)) = (
            report.get("context").and_then(Value::as_str),
            report.get("tree"),
        ) {
            let mut values = Vec::new();
            frames(tree, &mut values);
            parent_frames.insert(context.to_string(), values);
        }
    }
    let links: Vec<_> = reports
        .iter()
        .filter_map(|report| {
            let context = report.get("context")?.as_str()?.to_string();
            let parent = report.get("parentContext")?.as_str()?.to_string();
            let index = *frame_indexes.get(&context)?;
            let owner = parent_frames.get(&parent)?.get(index)?.clone();
            Some((context, parent, owner))
        })
        .collect();
    for (context, parent, (id, reference)) in links {
        if let Some(report) = reports
            .iter_mut()
            .find(|report| report.get("context").and_then(Value::as_str) == Some(parent.as_str()))
        {
            if let Some(tree) = report.get_mut("tree") {
                set_context(tree, &id, &context);
            }
        }
        if let Some(report) = reports
            .iter_mut()
            .find(|report| report.get("context").and_then(Value::as_str) == Some(context.as_str()))
        {
            report["frameOwner"] = json!({"id":id,"ref":reference});
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn normalize_deep_node(
    remote: &Value,
    parent: Option<&str>,
    shadow_host: Option<&str>,
    path: &str,
    include_sensitive: bool,
    max_nodes: usize,
    count: &mut usize,
    truncated: &mut bool,
    handles: &mut Vec<DeepNodeHandle>,
) -> Value {
    if *count >= max_nodes {
        *truncated = true;
        return json!({"truncated": true});
    }
    *count += 1;
    let graph_id = format!("n{}", *count);
    let value = remote.get("value").unwrap_or(&Value::Null);
    let node_type = value.get("nodeType").and_then(Value::as_u64).unwrap_or(0);
    let local_name = value
        .get("localName")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let shared_id = remote
        .get("sharedId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let attributes = value
        .get("attributes")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let slot_name = attributes
        .get(if local_name == "slot" { "name" } else { "slot" })
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let identity = ["id", "name", "type", "role", "slot"]
        .into_iter()
        .filter_map(|key| {
            attributes
                .get(key)
                .and_then(Value::as_str)
                .map(|value| format!("{key}={value}"))
        })
        .collect::<Vec<_>>()
        .join("|");
    let fingerprint = format!(
        "fp{:x}",
        Sha1::digest(format!("{path}|{node_type}|{local_name}|{identity}").as_bytes())
    );
    if !shared_id.is_empty() {
        handles.push(DeepNodeHandle {
            graph_id: graph_id.clone(),
            shared_id: shared_id.to_string(),
            fingerprint: fingerprint.clone(),
        });
    }
    let attributes = Value::Object(
        attributes
            .into_iter()
            .map(|(key, value)| {
                (
                    key,
                    if include_sensitive {
                        value
                    } else {
                        json!("<redacted>")
                    },
                )
            })
            .collect(),
    );
    let mut node = json!({
        "id": graph_id.clone(),
        "sharedId": shared_id,
        "fingerprint": fingerprint,
        "nodeType": node_type,
        "localName": if local_name.is_empty() { Value::Null } else { json!(local_name) },
        "namespace": value.get("namespaceURI"),
        "attributes": attributes,
        "nodeValue": if value.get("nodeValue").is_some() {
            if include_sensitive { value.get("nodeValue").cloned().unwrap_or(Value::Null) } else { json!("<redacted>") }
        } else { Value::Null },
        "childNodeCount": value.get("childNodeCount"),
        "domParent": parent,
        "shadowHost": shadow_host,
        "shadowMode": value.get("mode"),
        "uaWidget": value.get("agentfoxUAWidget").and_then(Value::as_bool).unwrap_or(false),
        "eventListeners": value.get("agentfoxEventListeners").cloned().unwrap_or_else(||json!([])),
        "eventListenersTruncated": value.get("agentfoxEventListenersTruncated").and_then(Value::as_bool).unwrap_or(false),
        "eventListenersUnavailable": value.get("agentfoxEventListenersUnavailable").and_then(Value::as_bool).unwrap_or(false),
        "protocolAccessibility":value.get("agentfoxAccessibility").cloned().unwrap_or_else(||json!({"available":false})),
        "composedParent": shadow_host.or(parent),
        "slotName": slot_name,
    });
    if !include_sensitive {
        if let Some(accessibility) = node
            .get_mut("protocolAccessibility")
            .and_then(Value::as_object_mut)
        {
            for field in ["name", "description", "value"] {
                if accessibility
                    .get(field)
                    .is_some_and(|value| !value.is_null())
                {
                    accessibility.insert(field.into(), json!("<redacted>"));
                }
            }
        }
    }
    let mut children = Vec::new();
    for (index, child) in value
        .get("children")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        children.push(normalize_deep_node(
            child,
            Some(&graph_id),
            shadow_host,
            &format!("{path}/{local_name}[{index}]"),
            include_sensitive,
            max_nodes,
            count,
            truncated,
            handles,
        ));
    }
    if let Some(object) = node.as_object_mut() {
        object.insert("children".into(), Value::Array(children));
        if let Some(shadow) = value.get("shadowRoot").filter(|value| !value.is_null()) {
            object.insert(
                "shadowRoot".into(),
                normalize_deep_node(
                    shadow,
                    None,
                    Some(&graph_id),
                    &format!("{path}/{local_name}#shadow"),
                    include_sensitive,
                    max_nodes,
                    count,
                    truncated,
                    handles,
                ),
            );
        }
    }
    node
}

fn link_deep_relationships(tree: &mut Value) {
    fn collect(
        node: &Value,
        slots: &mut Vec<(String, String, String)>,
        assigned: &mut Vec<(String, String, String)>,
    ) {
        let Some(object) = node.as_object() else {
            return;
        };
        let id = object.get("id").and_then(Value::as_str).unwrap_or_default();
        let local = object
            .get("localName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let slot = object
            .get("slotName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let host = object.get("shadowHost").and_then(Value::as_str);
        let parent = object.get("domParent").and_then(Value::as_str);
        if local == "slot" {
            if let Some(host) = host {
                slots.push((host.into(), slot.into(), id.into()));
            }
        } else if let Some(parent) = parent {
            assigned.push((parent.into(), slot.into(), id.into()));
        }
        for child in object
            .get("children")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            collect(child, slots, assigned);
        }
        if let Some(shadow) = object.get("shadowRoot") {
            collect(shadow, slots, assigned);
        }
    }
    fn apply(
        node: &mut Value,
        links: &HashMap<String, String>,
        nodes: &HashMap<String, Vec<String>>,
    ) {
        let Some(object) = node.as_object_mut() else {
            return;
        };
        if let Some(id) = object.get("id").and_then(Value::as_str).map(str::to_string) {
            if let Some(slot) = links.get(&id) {
                object.insert("assignedSlot".into(), json!(slot));
                object.insert("composedParent".into(), json!(slot));
            }
            if let Some(values) = nodes.get(&id) {
                object.insert("assignedNodes".into(), json!(values));
            }
            if let Some(shadow) = object
                .get("shadowRoot")
                .and_then(|value| value.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string)
            {
                object.insert("shadowRootId".into(), json!(shadow));
            }
        }
        if let Some(children) = object.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                apply(child, links, nodes);
            }
        }
        if let Some(shadow) = object.get_mut("shadowRoot") {
            apply(shadow, links, nodes);
        }
    }
    let mut slots = Vec::new();
    let mut assigned = Vec::new();
    collect(tree, &mut slots, &mut assigned);
    let mut links = HashMap::new();
    let mut nodes: HashMap<String, Vec<String>> = HashMap::new();
    for (parent, name, id) in assigned {
        if let Some((_, _, slot)) = slots
            .iter()
            .find(|(host, slot_name, _)| host == &parent && slot_name == &name)
        {
            links.insert(id.clone(), slot.clone());
            nodes.entry(slot.clone()).or_default().push(id);
        }
    }
    apply(tree, &links, &nodes);
}

fn apply_deep_refs(node: &mut Value, refs: &HashMap<String, String>) {
    let Some(object) = node.as_object_mut() else {
        return;
    };
    if let Some(reference) = object
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| refs.get(id))
    {
        object.insert("ref".into(), json!(reference));
    }
    if let Some(children) = object.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            apply_deep_refs(child, refs);
        }
    }
    if let Some(shadow) = object.get_mut("shadowRoot") {
        apply_deep_refs(shadow, refs);
    }
}

fn apply_deep_details(node: &mut Value, details: &HashMap<String, Value>, include_sensitive: bool) {
    let Some(object) = node.as_object_mut() else {
        return;
    };
    if let Some(id) = object.get("id").and_then(Value::as_str) {
        if let Some(detail) = details.get(id).and_then(Value::as_object) {
            for (key, value) in detail {
                let mut value = value.clone();
                if !include_sensitive {
                    match key.as_str() {
                        "accessibility" => {
                            if let Some(value) = value.as_object_mut() {
                                for field in ["name", "description"] {
                                    if value.contains_key(field) {
                                        value.insert(field.into(), json!("<redacted>"));
                                    }
                                }
                            }
                        }
                        "formState" => {
                            if let Some(value) = value.as_object_mut() {
                                if value.get("value").is_some_and(|value| !value.is_null()) {
                                    value.insert("value".into(), json!("<redacted>"));
                                }
                            }
                        }
                        "customProperties" => {
                            if let Some(value) = value.as_object_mut() {
                                for item in value.values_mut() {
                                    *item = json!("<redacted>");
                                }
                            }
                        }
                        "pseudo" => {
                            if let Some(pseudos) = value.as_object_mut() {
                                for pseudo in pseudos.values_mut().filter_map(Value::as_object_mut)
                                {
                                    if pseudo.contains_key("content") {
                                        pseudo.insert("content".into(), json!("<redacted>"));
                                    }
                                }
                            }
                        }
                        "adoptedStyleSheets" => {
                            if let Some(sheets) = value.as_array_mut() {
                                for sheet in sheets.iter_mut().filter_map(Value::as_object_mut) {
                                    if let Some(rules) =
                                        sheet.get_mut("rules").and_then(Value::as_array_mut)
                                    {
                                        for rule in rules {
                                            *rule = json!("<redacted>");
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                object.insert(key.clone(), value);
            }
        }
    }
    if let Some(children) = object.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            apply_deep_details(child, details, include_sensitive);
        }
    }
    if let Some(shadow) = object.get_mut("shadowRoot") {
        apply_deep_details(shadow, details, include_sensitive);
    }
}

fn collect_shadow_snapshot_elements(node: &Value, context: &str, output: &mut Vec<Value>) {
    let Some(object) = node.as_object() else {
        return;
    };
    let local_name = object
        .get("localName")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let accessibility = object
        .get("protocolAccessibility")
        .and_then(Value::as_object);
    let role = accessibility
        .and_then(|value| value.get("role"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let actionable = matches!(
        local_name,
        "a" | "button" | "input" | "textarea" | "select" | "summary"
    ) || matches!(
        role,
        "button" | "pushbutton" | "link" | "checkbox" | "radio" | "combobox" | "textbox"
    );
    if actionable
        && object
            .get("shadowHost")
            .is_some_and(|value| !value.is_null())
    {
        if let Some(reference) = object.get("ref").and_then(Value::as_str) {
            output.push(json!({
                "ref": reference,
                "role": if role == "pushbutton" { "button" } else { role },
                "name": accessibility.and_then(|value| value.get("name")).and_then(Value::as_str).unwrap_or_default(),
                "context": context,
                "shadow": true,
            }));
        }
    }
    if let Some(children) = object.get("children").and_then(Value::as_array) {
        for child in children {
            collect_shadow_snapshot_elements(child, context, output);
        }
    }
    if let Some(shadow) = object.get("shadowRoot") {
        collect_shadow_snapshot_elements(shadow, context, output);
    }
}

fn parse_element_point(value: &Value) -> Result<ElementPoint, DaemonError> {
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return Err(match error {
            "not-found" => not_found("Element did not match the target"),
            "not-visible" => bad_request("Element is not visible"),
            "disabled" => bad_request("Element is disabled"),
            "occluded" => bad_request("Element center is occluded"),
            _ => bad_request("Element is not interactable"),
        });
    }
    Ok(ElementPoint {
        x: value
            .get("x")
            .and_then(Value::as_i64)
            .ok_or_else(|| internal("element location has no x coordinate"))?,
        y: value
            .get("y")
            .and_then(Value::as_i64)
            .ok_or_else(|| internal("element location has no y coordinate"))?,
        checked: value
            .get("checked")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        disabled: value
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        editable: value
            .get("editable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        tag: value
            .get("tag")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        input_type: value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        viewport: (
            value
                .get("viewportWidth")
                .and_then(Value::as_i64)
                .unwrap_or(1),
            value
                .get("viewportHeight")
                .and_then(Value::as_i64)
                .unwrap_or(1),
        ),
    })
}

/// A browser that did not start: the status its cause asks for, with the cause
/// and detail an embedding host reads (contract C1).
fn launch_failure(error: LaunchError) -> DaemonError {
    let failure = match error.cause {
        LaunchCause::ProfileInUse | LaunchCause::EngineProfileLocked => conflict(error.message),
        LaunchCause::BadRequest => bad_request(error.message),
        _ => internal(error.message),
    };
    failure.with_details(json!({"cause": error.cause.as_str(), "detail": error.detail}))
}

fn browser_launch_error(error: String) -> DaemonError {
    if error.contains("profile in use") {
        conflict(error)
    } else {
        internal(error)
    }
}

fn browser_error(error: String) -> DaemonError {
    if error.contains("invalid argument") || error.contains("InvalidArgument") {
        bad_request(error)
    } else {
        internal(error)
    }
}

fn script_result(result: Value) -> Result<Value, DaemonError> {
    if result.get("type").and_then(Value::as_str) == Some("exception") {
        let details = result
            .get("exceptionDetails")
            .cloned()
            .unwrap_or(Value::Null);
        let mut message = details.to_string();
        message.truncate(64 * 1024);
        return Err(DaemonError::new(422, "javascript_error", message));
    }
    let remote = result
        .get("result")
        .ok_or_else(|| internal("script result has no remote value"))?;
    Ok(remote_to_json(remote))
}

fn remote_to_json(remote: &Value) -> Value {
    match remote.get("type").and_then(Value::as_str) {
        Some("undefined" | "null") => Value::Null,
        Some("string" | "boolean" | "number" | "bigint") => {
            remote.get("value").cloned().unwrap_or(Value::Null)
        }
        Some("array" | "set" | "nodelist" | "htmlcollection") => Value::Array(
            remote
                .get("value")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(remote_to_json)
                .collect(),
        ),
        Some("object" | "map") => {
            let mut object = Map::new();
            for entry in remote
                .get("value")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(pair) = entry.as_array() else {
                    continue;
                };
                let Some(key) = pair.first().and_then(Value::as_str) else {
                    continue;
                };
                if let Some(value) = pair.get(1) {
                    object.insert(key.to_string(), remote_to_json(value));
                }
            }
            Value::Object(object)
        }
        _ => remote
            .get("value")
            .cloned()
            .unwrap_or_else(|| remote.clone()),
    }
}

fn valid_js_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn sha1_hex(value: impl AsRef<[u8]>) -> String {
    let mut hash = Sha1::new();
    hash.update(value.as_ref());
    format!("{:x}", hash.finalize())
}

fn network_headers(value: &Value) -> Result<Value, DaemonError> {
    if value.is_array() {
        return Ok(value.clone());
    }
    let object = value
        .as_object()
        .ok_or_else(|| bad_request("network headers must be an object or BiDi header array"))?;
    if object.len() > 256 || !object.values().all(Value::is_string) {
        return Err(bad_request(
            "network headers are limited to 256 string values",
        ));
    }
    Ok(Value::Array(
        object
            .iter()
            .map(|(name, value)| json!({"name":name,"value":{"type":"string","value":value}}))
            .collect(),
    ))
}

fn normalize_downloads(events: &[Value], include_sensitive: bool) -> Vec<Value> {
    let mut records: Vec<Value> = Vec::new();
    for event in events {
        let Some(params) = event.get("params").and_then(Value::as_object) else {
            continue;
        };
        let Some(navigation) = params.get("navigation").and_then(Value::as_str) else {
            continue;
        };
        let index = records.iter().position(|record| {
            record.get("navigation").and_then(Value::as_str) == Some(navigation)
        });
        let target = if let Some(index) = index {
            &mut records[index]
        } else {
            records.push(json!({"navigation":navigation}));
            records.last_mut().expect("download was inserted")
        };
        if let Some(object) = target.as_object_mut() {
            for key in [
                "context",
                "navigation",
                "suggestedFilename",
                "timestamp",
                "status",
                "filepath",
            ] {
                if let Some(value) = params.get(key) {
                    object.insert(key.into(), value.clone());
                }
            }
            if let Some(url) = params.get("url").and_then(Value::as_str) {
                object.insert(
                    "url".into(),
                    json!(redact_journal_url(url, include_sensitive)),
                );
            }
            object.insert(
                "events".into(),
                json!(object.get("events").and_then(Value::as_array).map_or_else(
                    || vec![event.get("method").cloned().unwrap_or(Value::Null)],
                    |events| {
                        let mut events = events.clone();
                        events.push(event.get("method").cloned().unwrap_or(Value::Null));
                        events
                    }
                )),
            );
            if !include_sensitive {
                object.remove("filepath");
            }
        }
    }
    records
}

fn secure_download_records(directory: &Path, records: &mut [Value]) -> Result<(), DaemonError> {
    for record in records {
        if let Some(path) = record.get("filepath").and_then(Value::as_str) {
            let _ = secure_download_path(directory, Path::new(path))?;
        }
    }
    Ok(())
}

fn secure_download_path(
    directory: &Path,
    path: &Path,
) -> Result<(PathBuf, fs::Metadata), DaemonError> {
    let original = fs::symlink_metadata(path)
        .map_err(|error| not_found(format!("inspect downloaded file: {error}")))?;
    if crate::sys::is_link(&original) || !original.is_file() {
        return Err(bad_request("download result is not a regular file"));
    }
    if !crate::sys::owned_by_me(path, &original).unwrap_or(false) {
        return Err(bad_request(
            "download result is not owned by the current user",
        ));
    }
    let directory = directory
        .canonicalize()
        .map_err(|error| internal(format!("resolve download directory: {error}")))?;
    let path = path
        .canonicalize()
        .map_err(|error| not_found(format!("resolve downloaded file: {error}")))?;
    if !path.starts_with(&directory) {
        return Err(bad_request("download path escaped its private directory"));
    }
    crate::sys::set_private_file(&path)
        .map_err(|error| internal(format!("secure downloaded file: {error}")))?;
    let metadata = fs::metadata(&path)
        .map_err(|error| not_found(format!("inspect downloaded file: {error}")))?;
    Ok((path, metadata))
}

fn bounded_download_file(directory: &Path, path: &Path) -> Result<(u64, String), DaemonError> {
    let (path, metadata) = secure_download_path(directory, path)?;
    if metadata.len() > 512 * 1024 * 1024 {
        return Err(bad_request("download hashing is limited to 512 MiB"));
    }
    let mut file = fs::File::open(&path)
        .map_err(|error| internal(format!("open downloaded file: {error}")))?;
    let mut hash = Sha1::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| internal(format!("read downloaded file: {error}")))?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok((metadata.len(), format!("{:x}", hash.finalize())))
}

fn js_string(payload: &Value, key: &str) -> Result<String, DaemonError> {
    let value = required_str(payload, key)?;
    if value.len() > 1024 * 1024 {
        return Err(bad_request(format!("{key} is limited to 1 MiB")));
    }
    serde_json::to_string(&value).map_err(|error| internal(error.to_string()))
}

fn opfs_segments(payload: &Value) -> Result<String, DaemonError> {
    opfs_segments_for(payload, "path")
}

fn opfs_segments_for(payload: &Value, key: &str) -> Result<String, DaemonError> {
    let path = required_str(payload, key)?;
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty()
        || segments.len() > 32
        || segments.iter().any(|segment| {
            *segment == "." || *segment == ".." || segment.len() > 255 || segment.contains('\0')
        })
    {
        return Err(bad_request("OPFS path is invalid or too deep"));
    }
    serde_json::to_string(&segments).map_err(|error| internal(error.to_string()))
}

fn redact_storage_object(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        for value in object.values_mut() {
            *value = json!("<redacted>");
        }
    }
    value
}

fn redact_journal_url(raw: &str, include_sensitive: bool) -> String {
    if include_sensitive {
        return raw.to_string();
    }
    let Ok(mut parsed) = url::Url::parse(raw) else {
        return "<redacted-url>".into();
    };
    if !parsed.username().is_empty() {
        let _ = parsed.set_username("<redacted>");
    }
    if parsed.password().is_some() {
        let _ = parsed.set_password(Some("<redacted>"));
    }
    if parsed.query().is_some() {
        let names: Vec<String> = parsed.query_pairs().map(|(name, _)| name.into()).collect();
        parsed
            .query_pairs_mut()
            .clear()
            .extend_pairs(names.iter().map(|name| (name.as_str(), "<redacted>")));
    }
    if parsed.fragment().is_some() {
        parsed.set_fragment(Some("<redacted>"));
    }
    parsed.into()
}

fn redact_network_bodies(mut bodies: Value) -> Value {
    for part in ["request", "response"] {
        if bodies.get(part).is_some_and(|value| !value.is_null()) {
            bodies[part] = json!("<redacted>");
        }
    }
    bodies
}

fn journal_bytes(value: &Value, include_sensitive: bool) -> Value {
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let raw = value
        .get("value")
        .and_then(Value::as_str)
        .unwrap_or_default();
    json!({
        "type": kind,
        "value": if include_sensitive {
            match kind {
                "string" => raw.to_string(),
                "base64" => base64::engine::general_purpose::STANDARD
                    .decode(raw)
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .unwrap_or_else(|_| "<invalid-base64>".into()),
                _ => "<unknown-encoding>".into(),
            }
        } else {
            "<redacted>".into()
        }
    })
}

fn normalize_journal_headers(value: Option<&Value>, include_sensitive: bool) -> Value {
    Value::Array(
        value
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|header| {
                Some(json!({
                    "name": header.get("name")?.as_str()?,
                    "value": journal_bytes(header.get("value")?, include_sensitive),
                }))
            })
            .collect(),
    )
}

fn redact_nested_urls(value: &mut Value, include_sensitive: bool) {
    match value {
        Value::Array(values) => {
            for value in values {
                redact_nested_urls(value, include_sensitive)
            }
        }
        Value::Object(object) => {
            for (key, value) in object {
                if key.eq_ignore_ascii_case("url") {
                    if let Some(url) = value.as_str() {
                        *value = json!(redact_journal_url(url, include_sensitive));
                    }
                } else {
                    redact_nested_urls(value, include_sensitive)
                }
            }
        }
        _ => {}
    }
}

fn normalize_network_part(value: &Value, include_sensitive: bool) -> Value {
    let mut result = value.clone();
    let Some(object) = result.as_object_mut() else {
        return result;
    };
    if let Some(url) = object.get("url").and_then(Value::as_str) {
        object.insert(
            "url".into(),
            json!(redact_journal_url(url, include_sensitive)),
        );
    }
    if object.contains_key("headers") {
        object.insert(
            "headers".into(),
            normalize_journal_headers(value.get("headers"), include_sensitive),
        );
    }
    if let Some(cookies) = object.get_mut("cookies").and_then(Value::as_array_mut) {
        for cookie in cookies {
            if let Some(cookie) = cookie.as_object_mut() {
                if let Some(value) = cookie.get_mut("value") {
                    *value = journal_bytes(value, include_sensitive);
                }
            }
        }
    }
    result
}

fn network_record_complete(record: &Value) -> bool {
    record
        .get("events")
        .and_then(Value::as_array)
        .is_some_and(|events| {
            events.iter().any(|event| {
                matches!(
                    event.as_str(),
                    Some("network.responseCompleted" | "network.fetchError")
                )
            })
        })
}

fn network_body_collection_timed_out(value: &Value) -> bool {
    ["request", "response"].into_iter().any(|part| {
        value
            .pointer(&format!("/metadata/{part}/error"))
            .and_then(Value::as_str)
            .is_some_and(|error| error.contains("timed out"))
    })
}

fn normalize_network_events(events: &[Value], include_sensitive: bool) -> Vec<Value> {
    let mut records = Vec::<Value>::new();
    let mut positions = HashMap::<String, usize>::new();
    for event in events {
        let Some(params) = event.get("params") else {
            continue;
        };
        let Some(request) = params
            .get("request")
            .and_then(|request| request.get("request"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let index = *positions.entry(request.to_string()).or_insert_with(|| {
            let index = records.len();
            records.push(json!({
                "request": request,
                "events": [],
            }));
            index
        });
        let record = records[index]
            .as_object_mut()
            .expect("network record object");
        let method = event
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("network.unknown");
        record
            .entry("events")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .expect("network events array")
            .push(json!(method));
        for key in [
            "context",
            "navigation",
            "redirectCount",
            "timestamp",
            "isBlocked",
        ] {
            if let Some(value) = params.get(key) {
                record.insert(key.to_string(), value.clone());
            }
        }
        if let Some(agentfox) = event.get("agentfox") {
            record.insert("routing".into(), agentfox.clone());
        }
        if let Some(value) = params.get("request") {
            record.insert(
                "requestData".into(),
                normalize_network_part(value, include_sensitive),
            );
        }
        if let Some(value) = params.get("response") {
            record.insert(
                "response".into(),
                normalize_network_part(value, include_sensitive),
            );
        }
        if let Some(value) = params.get("initiator") {
            let mut value = value.clone();
            redact_nested_urls(&mut value, include_sensitive);
            record.insert("initiator".into(), value);
        }
        if let Some(value) = params.get("errorText") {
            record.insert(
                "errorText".into(),
                if include_sensitive {
                    value.clone()
                } else {
                    json!("<redacted>")
                },
            );
        }
    }
    for record in &mut records {
        let Some(mime) = record
            .get("response")
            .and_then(|response| response.get("mimeType"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        if mime.eq_ignore_ascii_case("text/event-stream") {
            let events = record.get("events").cloned().unwrap_or_else(|| json!([]));
            record["stream"] = json!({"kind":"server-sent-events","lifecycle":events,"messages":{"available":true,"source":"Firefox nsIEventSourceEventService"}});
        }
    }
    records
}

fn normalize_websocket_history(history: &Value, include_sensitive: bool) -> Vec<Value> {
    history
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|entry| {
            let mut value = entry.clone();
            if let Some(object) = value.as_object_mut() {
                if let Some(url) = object.get("url").and_then(Value::as_str) {
                    object.insert(
                        "url".into(),
                        json!(redact_journal_url(url, include_sensitive)),
                    );
                }
                if !include_sensitive {
                    if object.contains_key("protocols") {
                        object.insert("protocols".into(), json!("<redacted>"));
                    }
                    if object.contains_key("extensions") {
                        object.insert("extensions".into(), json!("<redacted>"));
                    }
                    if let Some(close) = object.get_mut("close").and_then(Value::as_object_mut) {
                        if close.contains_key("reason") {
                            close.insert("reason".into(), json!("<redacted>"));
                        }
                    }
                    if let Some(frame) = object.get_mut("frame").and_then(Value::as_object_mut) {
                        if frame.contains_key("payload") {
                            frame.insert("payload".into(), json!("<redacted>"));
                        }
                    }
                }
                object.insert("kind".into(), json!("websocket"));
            }
            value
        })
        .collect()
}

fn normalize_websocket_events(events: &[Value], include_sensitive: bool) -> Vec<Value> {
    events
        .iter()
        .filter(|event| {
            event.get("method").and_then(Value::as_str) == Some("agentfox:browser.webSocketEvent")
        })
        .filter_map(|event| event.get("params"))
        .map(|entry| {
            let mut value = entry.clone();
            if !include_sensitive {
                if let Some(object) = value.as_object_mut() {
                    if object.contains_key("url") {
                        object.insert("url".into(), json!("<redacted>"));
                    }
                    for key in ["protocols", "extensions"] {
                        if object.contains_key(key) {
                            object.insert(key.into(), json!("<redacted>"));
                        }
                    }
                    if let Some(close) = object.get_mut("close").and_then(Value::as_object_mut) {
                        if close.contains_key("reason") {
                            close.insert("reason".into(), json!("<redacted>"));
                        }
                    }
                    if let Some(frame) = object.get_mut("frame").and_then(Value::as_object_mut) {
                        if frame.contains_key("payload") {
                            frame.insert("payload".into(), json!("<redacted>"));
                        }
                    }
                }
            }
            value
        })
        .collect()
}

fn normalize_eventsource_events(events: &[Value], include_sensitive: bool) -> Vec<Value> {
    events
        .iter()
        .filter(|event| {
            event.get("method").and_then(Value::as_str) == Some("agentfox:browser.eventSourceEvent")
        })
        .filter_map(|event| event.get("params"))
        .map(|entry| {
            let mut value = entry.clone();
            if !include_sensitive {
                if let Some(message) = value.get_mut("message").and_then(Value::as_object_mut) {
                    if message.contains_key("data") {
                        message.insert("data".into(), json!("<redacted>"));
                    }
                    if message.contains_key("id") {
                        message.insert("id".into(), json!("<redacted>"));
                    }
                }
            }
            value
        })
        .collect()
}

fn normalize_console_event(event: &Value, include_sensitive: bool) -> Option<Value> {
    let params = event.get("params")?;
    let mut entry = params.clone();
    let object = entry.as_object_mut()?;
    if !include_sensitive {
        if object.contains_key("text") {
            object.insert("text".into(), json!("<redacted>"));
        }
        if let Some(args) = object.get_mut("args").and_then(Value::as_array_mut) {
            for argument in args {
                *argument = json!({"type": argument.get("type").and_then(Value::as_str), "value": "<redacted>"});
            }
        }
    }
    if let Some(source) = object.get_mut("source").and_then(Value::as_object_mut) {
        if let Some(url) = source.get("url").and_then(Value::as_str) {
            source.insert(
                "url".into(),
                json!(redact_journal_url(url, include_sensitive)),
            );
        }
    }
    if let Some(agentfox) = event.get("agentfox") {
        object.insert("routing".into(), agentfox.clone());
    }
    redact_nested_urls(&mut entry, include_sensitive);
    Some(entry)
}

fn cookie_to_json(cookie: &Value) -> Value {
    let mut cookie = cookie.clone();
    if let Some(value) = cookie.get_mut("value") {
        *value = match value.get("type").and_then(Value::as_str) {
            Some("string") => value.get("value").cloned().unwrap_or(Value::Null),
            Some("base64") => value
                .get("value")
                .and_then(Value::as_str)
                .and_then(|value| base64::engine::general_purpose::STANDARD.decode(value).ok())
                .map(|value| String::from_utf8_lossy(&value).into_owned())
                .map(Value::String)
                .unwrap_or(Value::Null),
            _ => Value::Null,
        };
    }
    cookie
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
#[cfg(test)]
mod launch_failure_tests {
    use super::*;

    #[test]
    fn a_failed_start_keeps_its_cause_and_detail() {
        for (cause, status) in [
            (LaunchCause::ProfileInUse, 409),
            (LaunchCause::EngineProfileLocked, 409),
            (LaunchCause::BadRequest, 400),
            (LaunchCause::ProfilePathSymlink, 500),
            (LaunchCause::EngineExited, 500),
            (LaunchCause::BidiTimeout, 500),
        ] {
            let error = launch_failure(
                LaunchError::new(cause, "failed").with_detail("holder_pid=1 holder_alive=false"),
            );
            assert_eq!(error.status, status);
            assert_eq!(error.message, "failed");
            assert_eq!(
                error.details,
                Some(json!({"cause": cause.as_str(), "detail": "holder_pid=1 holder_alive=false"}))
            );
        }
    }
}
