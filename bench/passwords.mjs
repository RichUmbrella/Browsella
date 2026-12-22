// SPDX-License-Identifier: GPL-3.0-or-later
// Saving, filling, changing and keeping passwords on local https pages, in both kinds of tab.
// node bench/passwords.mjs <binary> [first|later|keep]   (the parts can run side by side, each on its own display; needs an X display, certutil and openssl)
// The desktop's keyring is never touched: `secret-tool` is a stand-in writing to the throwaway profile, and there is no session bus.
import {spawn,execFileSync} from 'node:child_process'; import fs from 'node:fs'; import http from 'node:http'; import https from 'node:https'; import {randomBytes} from 'node:crypto'; import {tmpdir} from 'node:os'; import {skipSetup} from './skip-setup.mjs';
const bin=process.argv[2],part=process.argv[3],s=ms=>new Promise(r=>setTimeout(r,ms)),pw=()=>'t-'+randomBytes(9).toString('hex');
const prof=fs.mkdtempSync(tmpdir()+'/everyday-'),run=(p,...a)=>execFileSync(p,a,{cwd:prof,stdio:'pipe'});fs.writeFileSync(prof+'/filter-lists-checked','');
fs.mkdirSync(prof+'/bin');fs.writeFileSync(prof+'/bin/secret-tool',`#!/bin/sh
f="${prof}/ring-$(printf %s "$*" | sed 's/.* //')"
case $1 in store) cat > "$f";; lookup) cat "$f" 2>/dev/null;; esac
`,{mode:0o755});
process.env.PATH=prof+'/bin:'+process.env.PATH;process.env.DBUS_SESSION_BUS_ADDRESS='unix:path='+prof+'/no-bus';
// A certificate authority only this profile trusts.
run('openssl','req','-x509','-newkey','rsa:2048','-nodes','-keyout','ca.key','-out','ca.pem','-days','2','-subj','/CN=Test CA','-addext','basicConstraints=critical,CA:TRUE');
run('openssl','req','-newkey','rsa:2048','-nodes','-keyout','s.key','-out','s.csr','-subj','/CN=site.localhost');fs.writeFileSync(prof+'/ext','subjectAltName=DNS:site.localhost,DNS:other.localhost');
run('openssl','x509','-req','-in','s.csr','-CA','ca.pem','-CAkey','ca.key','-CAcreateserial','-out','s.pem','-days','2','-extfile','ext');
for(const d of['.pki/nssdb','.local/share/pki/nssdb']){fs.mkdirSync(prof+'/'+d,{recursive:true});run('certutil','-N','-d','sql:'+d,'--empty-password');run('certutil','-A','-d','sql:'+d,'-n','test','-t','C,,','-i','ca.pem')}
const web=(q,r)=>{r.setHeader('content-type','text/html');if(q.url.includes('noref'))r.setHeader('referrer-policy','no-referrer');const n=q.url.slice(1).split('?')[0];q.resume();r.end(`<title>${n}</title><body><h1>${n}</h1>`+(n.startsWith('login')?'<form method=post action=/welcome'+(n.includes('top')?' target=_top':'')+'><input id=u name=username autocomplete=username><input id=p name=password type=password><button id=b>Sign in</button></form>':n.startsWith('framed')?`<iframe src="https://other.localhost:${tls}/login-${n}"></iframe>`:''))};
const srv=https.createServer({key:fs.readFileSync(prof+'/s.key'),cert:fs.readFileSync(prof+'/s.pem')},web),plain=http.createServer(web);await new Promise(r=>srv.listen(0,r));await new Promise(r=>plain.listen(0,r));const tls=srv.address().port,O='https://site.localhost:'+tls,Q='https://other.localhost:'+tls;
let c,port,uiT;const start=async(...urls)=>{fs.rmSync(prof+'/DevToolsActivePort',{force:true});c=spawn(bin,[...(globalThis.X??[]),'--ozone-platform='+(process.env.PLAT??'x11'),'--password-store=basic','--user-data-dir='+prof,'--remote-debugging-port=0',...urls],{detached:true,stdio:'ignore',env:{...process.env,HOME:prof}});c.done=new Promise(r=>c.on('exit',(a,b)=>r(b??a)));for(let i=0;i<60&&!port;i++){await s(150);port=(()=>{try{return fs.readFileSync(prof+'/DevToolsActivePort','utf8').split('\n')[0]}catch{}})()}await s(1500)};
const list=async()=>(await(await fetch(`http://127.0.0.1:${port}/json`)).json());
const ev=async(t,x)=>{const w=new WebSocket(t.webSocketDebuggerUrl);await new Promise((r,j)=>{w.onopen=r;w.onerror=j});return new Promise(r=>{w.onmessage=e=>{const m=JSON.parse(e.data);if(m.id!==1)return;r(m.result?.result?.value);w.close()};w.send(JSON.stringify({id:1,method:'Runtime.evaluate',params:{expression:x,returnByValue:true,awaitPromise:true,userGesture:true}}));setTimeout(()=>r(null),4000)})};
const cmd=async o=>{uiT??=(await list()).find(t=>/^browsella:\/\/chrome\/$/.test(t.url));const r=await ev(uiT,`new Promise(r=>cefQuery({request:${JSON.stringify(JSON.stringify(o))},onSuccess:v=>r('ok'+v),onFailure:(c,e)=>r('no '+e)}))`);return r?.startsWith('ok')?JSON.parse(r.slice(2)||'{}'):{error:r}};
const st=()=>cmd({type:'state'});
const until=async f=>{for(let i=0;i<30;i++){const v=await f();if(v)return v;await s(120)}return null};
let bad=0;const T=async(n,f)=>{let ok=false,d='';try{ok=await until(f)}catch(e){d=String(e).slice(0,150)}if(!ok){bad++;const x=await st().catch(()=>null);d+=' '+JSON.stringify(x?.tabs?.map(t=>[t.id,t.title,t.url?.replace(/.*:\d+/,'')]))+' active '+x?.activeId}console.log(ok?'PASS':'FAIL',n,d)};
const act=x=>x.tabs?.find(t=>t.id===x.activeId);const page=async n=>(await list()).find(t=>t.url.endsWith('/'+n));
const done=async()=>{console.log(bad?bad+' failed':'all passed');try{process.kill(-c.pid,'SIGKILL')}catch{};await s(300);fs.rmSync(prof,{recursive:true,force:true,maxRetries:5});process.exit(bad?1:0)};
const saved=async()=>(await cmd({type:'getPasswords'})),known=async(o,u)=>(await cmd({type:'revealPassword',origin:o,username:u})).revealed?.password;
const tab=async()=>{const a=act(await st());return (await list()).find(t=>t.type==='page'&&t.url===a.url)},go=async u=>{await cmd({type:'navigate',input:u});await until(async()=>{const a=act(await st());return a.url===u&&!a.loading});await s(300)};
const type=(u,p)=>`document.getElementById('u').value=${JSON.stringify(u)};document.getElementById('p').value=${JSON.stringify(p)};`,signIn=async(u,p)=>ev(await tab(),type(u,p)+"document.getElementById('b').click()");
const ask=async()=>(await st()).ask,reply=async label=>{const card=(await list()).find(t=>t.url.startsWith('browsella://popover/'));
 return until(()=>ev(card,`(()=>{const b=[...document.querySelectorAll('[role=dialog] button')].find(b=>(b.getAttribute('aria-label')??b.textContent).includes(${JSON.stringify(label)}));b?.click();return !!b})()`))};
const quiet=async n=>{await s(2300);const a=await ask();await T(n,()=>a==null)};
await start();await skipSetup(port);uiT=null;await s(400);await T('vault opens',async()=>(await saved()).passwordStore==='keyring');const all={};
await cmd({type:'newTab'});
for(const w of[0,1].filter(w=>!part||part===['first','later'][w])){const N=['first','later'][w],u='user'+w,a=pw(),b=pw();await cmd({type:'activate',id:(await st()).tabs[w].id});
 await go(O+'/login');await signIn(u,a);await T(N+' tab: offers to save',async()=>{const k=await ask();return k?.type==='savePassword'&&k.username===u&&k.update===false});await reply('Save');await T(N+' tab: saved',async()=>(await known(O,u))===a);
 await go(O+'/login?again');await T(N+' tab: offers to fill',async()=>{const k=await ask();return k?.type==='fillPassword'&&k.usernames.includes(u)});await reply('Fill login for '+u);await T(N+' tab: filled',async()=>(await ev(await tab(),"document.getElementById('u').value+' '+document.getElementById('p').value"))===u+' '+a);
 await signIn(u,a);await quiet(N+' tab: known login, no question');
 await go(O+'/login?new');await cmd({type:'popover',kind:null});await signIn(u,b);await T(N+' tab: offers to update',async()=>{const k=await ask();return k?.type==='savePassword'&&k.update===true});await reply('Update');await T(N+' tab: updated',async()=>(await known(O,u))===b);all[u]=b;
 await go(O+'/app');await ev(await tab(),`fetch('/api/login',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({email:'json${w}@test.example',password:${JSON.stringify(a)}})}).then(()=>1)`);await T(N+' tab: sign-in by script',async()=>(await ask())?.username===`json${w}@test.example`);await reply('Not now');await s(300);await T(N+' tab: not now saves nothing',async()=>(await known(O,`json${w}@test.example`))===undefined);
 await go('http://site.localhost:'+plain.address().port+'/login');await signIn('x',a);await quiet(N+' tab: nothing on http');
 for(const how of['framed','framed-top','framed-noref-top']){await go(O+'/'+how);await s(300);const f=(await list()).find(t=>t.url.endsWith('/login-'+how));await ev(f,type('framed',a)+"document.getElementById('b').click()");await quiet(N+" tab: nothing from another site's frame, "+how)}
 await go(O+'/login-noref');await signIn('hidden',a);await T(N+' tab: a page that hides its address',async()=>(await ask())?.username==='hidden');await reply('Not now');
}
if(!part||part==='keep'){for(const u of['user0','user1'].filter(u=>!all[u])){all[u]=pw();await cmd({type:'addPassword',site:O,username:u,password:all[u]})}
await go(Q+'/login');await signIn('n',pw());await T('other site asks',async()=>(await ask())?.type==='savePassword');await reply('Never');await go(Q+'/login');await signIn('n',pw());await quiet('never for this site');await T('never list',async()=>(await saved()).neverSave.join()===Q);
const raw=()=>fs.readdirSync(prof,{recursive:true,withFileTypes:true}).filter(e=>e.isFile()).filter(e=>{try{const t=fs.readFileSync(e.parentPath+'/'+e.name);return Object.values(all).some(p=>t.includes(p)||t.includes(Buffer.from(p,'utf16le')))}catch{return false}}).map(e=>e.name);
cmd({type:'closeWindow'}).catch(()=>{});await Promise.race([c.done,s(6000)]);port=uiT=null;const leak=raw();await T('no password in any file: '+leak,()=>!leak.length);
await start();for(const u in all)await T('after a restart: '+u,async()=>(await known(O,u))===all[u]);
await cmd({type:'editPassword',origin:O,username:'user0',new_username:'renamed'});await cmd({type:'editPassword',origin:O,username:'user0',newUsername:'renamed'});await T('renamed',async()=>(await known(O,'renamed'))===all.user0);await cmd({type:'deletePassword',origin:O,username:'user1'});await T('deleted',async()=>(await known(O,'user1'))===undefined);}
srv.closeAllConnections();plain.closeAllConnections();await done();
