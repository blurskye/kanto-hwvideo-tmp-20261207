// Production-bundle browser regression; owned data and loopback-only model.
// node web-goal-status.mjs PLAYWRIGHT_MODULE CHROME PACKAGE OUTPUT
// Browser automation is not authored application JavaScript.
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {createServer} from 'node:http';
import {spawn} from 'node:child_process';
import {mkdir, mkdtemp, open, readFile, writeFile} from 'node:fs/promises';
import {resolve, join} from 'node:path';
const [modulePath, executablePath, packageArg, outArg] = process.argv.slice(2);
assert(modulePath && executablePath && packageArg && outArg);
const bundle = resolve(packageArg), out = resolve(outArg);
await mkdir(out, {recursive:true});
const workers = process.env.KANTO_WORKER_CHECK === '1' ? await import('./web-workers-scenario.mjs') : null;
// Unix-domain socket paths must fit sun_path; keep the worker fixture short.
const root = await mkdtemp(workers ? '/tmp/kanto-workers-' : join(out, 'goal-status-'));
if(workers) await writeFile(join(out,'current.txt'),root+'\n');
const wait = ms => new Promise(r => setTimeout(r, ms));
const listen = server => new Promise(r => server.listen(0, '127.0.0.1', r));
const close = server => new Promise(r => server.close(r));
let calls = 0;
const model = createServer(async (req, res) => {
  try {
    assert.equal(req.headers.authorization, 'Bearer fixture-only');
    if (req.url === '/models') {
      res.writeHead(200, {'Content-Type':'application/json'});
      return res.end(JSON.stringify({data:[{id:'goal-fixture', limit:{context:100000, output:1000}, modalities:{input:['text'],output:['text']}, reasoning:false}]}));
    }
    assert.equal(req.url, '/infer');
    let raw = '';
    for await (const part of req) { raw += part; assert(raw.length < 4*1024*1024); }
    const body = JSON.parse(raw);
    assert.equal(body.model, 'goal-fixture');
    assert.equal(body.stream, true);
    const number = ++calls;
    if (workers) return await workers.infer(body, res);
    await wait(1200); // Exercise the active pursuit timer before terminal delivery.
    res.writeHead(200, {'Content-Type':'text/event-stream'});
    res.end(`data: ${JSON.stringify({choices:[{index:0,delta:{content:`Fixture answer ${number}`},finish_reason:null}]})}\n\ndata: ${JSON.stringify({choices:[{index:0,delta:{},finish_reason:'stop'}]})}\n\ndata: [DONE]\n\n`);
  } catch (error) { res.writeHead(500); res.end(String(error)); }
});
await listen(model);
const remote = `http://127.0.0.1:${model.address().port}`;
if(workers) await writeFile(join(root,'fixture-model.json'),JSON.stringify({port:model.address().port,paidInference:false}));
const reserve = createServer(); await listen(reserve);
const port = reserve.address().port; await close(reserve);
const origin = `http://localhost:${port}`;
const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => ['PATH','LANG','LC_ALL','SSL_CERT_FILE','NIX_SSL_CERT_FILE','LD_LIBRARY_PATH'].includes(k)));
for (const name of ['HOME','XDG_CONFIG_HOME','XDG_DATA_HOME','XDG_CACHE_HOME','XDG_RUNTIME_DIR']) {
  env[name] = join(root, name.toLowerCase()); await mkdir(env[name], {mode:0o700});
}
Object.assign(env, {KANTO_DATA_DIR:join(root,'data'), DIOXUS_PUBLIC_PATH:join(bundle,'public'), IP:'127.0.0.1', PORT:String(port), KANTO_DAEMON_PORT:String(port), NO_PROXY:'localhost,127.0.0.1,::1'});
const log = await open(join(root,'daemon.log'),'w');
const daemon = spawn(join(bundle,'kanto-daemon'), [], {env,cwd:bundle,stdio:['ignore',log.fd,log.fd]});
let browser, page;
const errors = [];
const request = async (path, body={}, bound=true) => page.evaluate(async ({path,body,bound}) => {
  const headers = {'Content-Type':'application/json'};
  if (bound) {
    const status = await fetch('/api/auth/status',{method:'POST',headers,body:'{}'});
    const {binding} = await status.json();
    if (!binding) throw Error('No fixture binding');
    headers['x-kanto-runtime']=binding.runtime_id;
    headers['x-kanto-principal']=binding.principal_id;
    headers['x-kanto-session']=binding.session_id;
  }
  const response = await fetch(path,{method:'POST',headers,body:JSON.stringify(body)});
  return {status:response.status,value:await response.json()};
},{path,body,bound});
const ok = async (...args) => { const r=await request(...args); assert.equal(r.status,200,JSON.stringify(r)); return r.value; };
const hydrated = async () => page.waitForFunction(() => {
  const node=document.getElementById('kanto-appearance-policy');
  return node && !node.textContent.includes('prefers-color-scheme');
});
try {
  for (let n=0;n<300;n++) {
    assert.equal(daemon.exitCode,null,'Owned daemon exited');
    try { if ((await fetch(origin)).ok) break; } catch {}
    if(n===299) throw Error('Owned daemon startup timeout');
    await wait(100);
  }
  const {chromium}=createRequire(import.meta.url)(modulePath);
  browser=await chromium.launch({executablePath,headless:true});
  const context=await browser.newContext({viewport:{width:1280,height:900}});
  await context.route('**/*',route=>new URL(route.request().url()).origin===origin ? route.continue() : route.abort());
  page=await context.newPage();
  page.on('pageerror',e=>errors.push(String(e)));
  await page.goto(origin);
  const token=(await readFile(join(root,'data','initialization-token'),'utf8')).trim();
  await ok('/api/provider/setup/complete',{request:{initialization_token:token,username:'goal-fixture',password:'disposable fixture password'}},false);
  await page.goto(origin);
  if(await page.locator('input[autocomplete="current-password"]').count()) {
    await page.locator('input[autocomplete="username"]').fill('goal-fixture');
    await page.locator('input[autocomplete="current-password"]').fill('disposable fixture password');
    await page.getByRole('button',{name:'Sign in',exact:true}).click();
  }
  await page.getByRole('button',{name:'Settings',exact:true}).waitFor();
  await ok('/api/provider/accounts/connect',{request:{operation_id:'goal-fixture-connect',expected_revision:null,id:'goal-fixture-account',provider_id:'custom',label:'Owned goal fixture',credential:JSON.stringify({api_key:'fixture-only',models_url:remote+'/models',inference_url:remote+'/infer',protocol:'openai_compatible'})}});
  const config=await ok('/api/app/configuration/load');
  if(workers) workers.configure(config);
  const agent=config.agents.find(a=>a.is_main_agent);
  config.default_runtime={agent_id:agent.id,provider_id:'custom',model_id:'goal-fixture',thinking_variant:'Default'};
  await ok('/api/app/configuration/save',{configuration:config});
  await page.reload(); await hydrated();
  if(workers) {
    await workers.run({page,ok,request,root,wait,hydrated});
    assert.deepEqual(errors,[]);
    await writeFile(join(root,'result.json'),JSON.stringify({passed:true,calls,paidInference:false,nativeWorkerTools:true,nativeWorkerCommand:true,independentHistory:true,workerIdentityIsolation:true,botCreated:process.env.KANTO_WORKER_BOT==='1',workerTree:true,subtreeCancellation:true,errors},null,2));
    console.log(`PASS ${root}`);
  } else {
  const send=async text=> {
    const number=calls+1;
    await page.getByRole('textbox',{name:'Message Kanto Bot',exact:true}).fill(text);
    await page.getByRole('button',{name:'Send message',exact:true}).click();
    await page.getByText(`Fixture answer ${number}`,{exact:true}).waitFor({timeout:30000});
    await page.getByRole('button',{name:'Stop generating',exact:true}).waitFor({state:'detached',timeout:30000});
    await wait(300);
    assert.equal(await page.getByText(/Goal achieved/).count(),0);
  };
  await send('First ordinary message');
  await send('Another ordinary message');
  assert.equal(await page.locator('[aria-label="Chat goal"]').count(),0);
  await page.screenshot({path:join(root,'no-goal.png'),fullPage:true});
  const {chats}=await ok('/api/conversations/page',{
    request:{group:'All',query:'',after:null,limit:100},
  });
  const chat=chats[0].id;
  const empty=await ok('/api/conversations/goal',{chat_id:chat});
  assert.equal(empty.value,null);
  await ok('/api/conversations/goal/save',{chat_id:chat,expected_revision:empty.revision,value:'Verify the whole migration'});
  await page.reload(); await hydrated();
  await page.locator(`button[data-chat-id="${chat}"]`).first().click();
  await page.locator('[aria-label="Chat goal"]').waitFor();
  await send('A response is not proof that the whole goal is achieved');
  assert.equal(await page.locator('[aria-label="Chat goal"]').count(),1);
  assert.equal(await page.getByText('Pursuing goal',{exact:true}).count(),0);
  assert.equal((await ok('/api/conversations/goal',{chat_id:chat})).value,'Verify the whole migration');
  await page.screenshot({path:join(root,'goal-still-active.png'),fullPage:true});
  await page.getByRole('button',{name:'Clear goal',exact:true}).click();
  await page.locator('[aria-label="Chat goal"]').waitFor({state:'detached'});
  await send('Ordinary message after clearing');
  await page.screenshot({path:join(root,'cleared-goal.png'),fullPage:true});
  assert.equal(calls,4,'No hidden planning/inference replay');
  assert.deepEqual(errors,[]);
  await writeFile(join(root,'result.json'),JSON.stringify({passed:true,calls,paidInference:false,noGoalBadge:true,explicitGoalRetained:true,clearPreserved:true,errors},null,2));
  console.log(`PASS ${root}`);
  }
} catch(error) {
  if(page) {
    await page.screenshot({path:join(root,'failure.png'),fullPage:true}).catch(()=>{});
    await writeFile(join(root,'failure.txt'),String(error));
    await writeFile(join(root,'chat-targets.json'),JSON.stringify(await page.locator('button[data-chat-id]').evaluateAll(nodes=>nodes.map(n=>{
      const r=n.getBoundingClientRect(); const hit=document.elementFromPoint(r.x+r.width/2,r.y+r.height/2);
      return {id:n.dataset.chatId,text:n.textContent,rect:{x:r.x,y:r.y,width:r.width,height:r.height},hit:hit?.outerHTML.slice(0,500),ancestors:[n.parentElement?.outerHTML.slice(0,500)]};
    })).catch(()=>[]),null,2));
  }
  throw error;
} finally {
  if(browser) await browser.close();
  daemon.kill('SIGTERM');
  if(daemon.exitCode===null) await new Promise(r=>daemon.once('exit',r));
  await log.close();
  await close(model);
  await writeFile(join(root,'processes.json'),JSON.stringify({daemonStopped:daemon.exitCode!==null,browserStopped:!browser?.isConnected(),modelStopped:!model.listening,paidInference:false},null,2));
}
