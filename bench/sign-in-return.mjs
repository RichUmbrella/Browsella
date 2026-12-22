// SPDX-License-Identifier: GPL-3.0-or-later
// Signing in for another program: the page's way back to it (its own address, or one on this computer) works without a click, and can't be abused.
// node bench/sign-in-return.mjs <binary> [first|later|app]   (first, later: one kind of tab only; app: an installed web app's own sign-in; needs an X display: xvfb-run)
// `xdg-open` is a stand-in that only writes down what it was asked to open.
import {spawn,execFileSync} from 'node:child_process'; import fs from 'node:fs'; import http from 'node:http'; import {tmpdir} from 'node:os'; import {skipSetup} from './skip-setup.mjs';
const bin=process.argv[2],s=ms=>new Promise(r=>setTimeout(r,ms));
const srv=http.createServer((q,r)=>{r.setHeader('content-type','text/html');const n=q.url.slice(1)||'root';r.end(`<title>${n}</title><body style="height:4000px"><h1>${n}</h1><p>umbrella one umbrella two umbrella</p><input id=i autofocus><a id=l href="/linked">l</a> <a id=b target=_blank href="/blank">b</a><form action="/form"><input name=q></form>`)}).listen(0,'127.0.0.1');await s(80);const P=srv.address().port,U=n=>`http://a.localhost:${P}/${n}`;
const prof=fs.mkdtempSync(tmpdir()+'/everyday-');for(const f of['filter-lists-checked','password-manager-off'])fs.writeFileSync(prof+'/'+f,'');
let c,port,uiT;const start=async(...urls)=>{fs.rmSync(prof+'/DevToolsActivePort',{force:true});c=spawn(bin,[...(globalThis.X??[]),'--ozone-platform='+(process.env.PLAT??'x11'),'--password-store=basic','--user-data-dir='+prof,'--remote-debugging-port=0',...urls],{detached:true,stdio:'ignore',env:{...process.env,HOME:prof}});c.done=new Promise(r=>c.on('exit',(a,b)=>r(b??a)));for(let i=0;i<60&&!port;i++){await s(150);port=(()=>{try{return fs.readFileSync(prof+'/DevToolsActivePort','utf8').split('\n')[0]}catch{}})()}await s(1500)};
const list=async()=>(await(await fetch(`http://127.0.0.1:${port}/json`)).json());
const ev=async(t,x)=>{const w=new WebSocket(t.webSocketDebuggerUrl);await new Promise((r,j)=>{w.onopen=r;w.onerror=j});return new Promise(r=>{w.onmessage=e=>{const m=JSON.parse(e.data);if(m.id!==1)return;r(m.result?.result?.value);w.close()};w.send(JSON.stringify({id:1,method:'Runtime.evaluate',params:{expression:x,returnByValue:true,awaitPromise:true,userGesture:true}}));setTimeout(()=>r(null),4000)})};
const cmd=async o=>{uiT??=(await list()).find(t=>/^browsella:\/\/chrome\/$/.test(t.url));const r=await ev(uiT,`new Promise(r=>cefQuery({request:${JSON.stringify(JSON.stringify(o))},onSuccess:v=>r('ok'+v),onFailure:(c,e)=>r('no '+e)}))`);return r?.startsWith('ok')?JSON.parse(r.slice(2)||'{}'):{error:r}};
const st=()=>cmd({type:'state'});
const key=(...k)=>execFileSync('python3',['-c',`import sys,time;from Xlib import display,X,XK;from Xlib.ext import xtest;d=display.Display()
for c in sys.argv[1:]:
  ks=[d.keysym_to_keycode(XK.string_to_keysym(k)) for k in c.split('+')]
  for k in ks: xtest.fake_input(d,X.KeyPress,detail=k)
  for k in ks[::-1]: xtest.fake_input(d,X.KeyRelease,detail=k)
  d.sync();time.sleep(.04)`,...k]);
const C='Control_L',S='Shift_L',A='Alt_L';let bad=0;
const until=async f=>{for(let i=0;i<30;i++){const v=await f();if(v)return v;await s(120)}return null};
const T=async(n,f)=>{let ok=false,d='';try{ok=await until(f)}catch(e){d=String(e).slice(0,150)}if(!ok){bad++;const x=await st().catch(()=>null);d+=' '+JSON.stringify(x?.tabs?.map(t=>[t.id,t.title,t.url?.replace(/.*:\d+/,'')]))+' active '+x?.activeId}console.log(ok?'PASS':'FAIL',n,d)};
const act=x=>x.tabs?.find(t=>t.id===x.activeId);const page=async n=>(await list()).find(t=>t.url.endsWith('/'+n));
const done=async()=>{console.log(bad?bad+' failed':'all passed');try{process.kill(-c.pid,'SIGKILL')}catch{};await s(300);fs.rmSync(prof,{recursive:true,force:true,maxRetries:5});process.exit(bad?1:0)};


const click=(x,y)=>execFileSync('python3',['-c',`import sys,time;from Xlib import display,X;from Xlib.ext import xtest;d=display.Display();xtest.fake_input(d,X.MotionNotify,x=int(sys.argv[1]),y=int(sys.argv[2]));d.sync();time.sleep(.1);xtest.fake_input(d,X.ButtonPress,1);d.sync();time.sleep(.05);xtest.fake_input(d,X.ButtonRelease,1);d.sync()`,String(x),String(y)]);

fs.mkdirSync(prof+'/bin');fs.writeFileSync(prof+'/bin/xdg-open',`#!/bin/sh\necho "$1" >> "${prof}/opened"\n`,{mode:0o755});process.env.PATH=prof+'/bin:'+process.env.PATH;
for(const k of['XDG_CONFIG_HOME','XDG_DATA_HOME','XDG_CACHE_HOME'])delete process.env[k];process.env.DBUS_SESSION_BUS_ADDRESS='unix:path='+prof+'/no-bus';
const opened=()=>{try{return fs.readFileSync(prof+'/opened','utf8').trim().split('\n').filter(Boolean)}catch{return[]}};const hits=[];
const APP='testapp://auth/callback?code=',PORT=srv.address().port,html=(r,b,t='sign in')=>{r.setHeader('content-type','text/html');r.end(`<title>${t}</title><h1>${t}</h1>${b}`)};
const base=srv.listeners('request')[0];srv.removeAllListeners('request');srv.on('request',(q,r)=>{const u=new URL(q.url,'http://x'),n=u.pathname.slice(1),to=l=>{r.statusCode=302;r.setHeader('location',l);r.end()};
 if(n==='script')return html(r,`<script>setTimeout(()=>location='${APP}script',300)</script>`);
 if(n==='replace')return html(r,`<script>setTimeout(()=>location.replace('${APP}replace'),300)</script>`);
 if(n==='moves')return html(r,`<script>location='${APP}moves';setTimeout(()=>location='/typed',50)</script>`);
 if(n==='meta')return html(r,`<meta http-equiv=refresh content="0;url=${APP}meta">`);
 if(n==='form')return html(r,`<form method=post action=/posted><input name=u></form><script>setTimeout(()=>document.forms[0].submit(),300)</script>`);
 if(n==='posted')return to(APP+'form');
 if(n==='direct')return to(APP+'direct');
 if(n==='hop')return to(`http://b.localhost:${PORT}/hop2`);if(n==='hop2')return to(APP+'hop');
 if(n==='local')return to(`http://127.0.0.1:${PORT}/callback?code=local`);
 if(n==='callback'){hits.push(u.search);return html(r,'','signed in, back to the app')}
 if(n==='again')return html(r,`<script>let k=0;setInterval(()=>location='${APP}again'+k++,400)</script>`);
 if(n==='frame')return html(r,`<iframe src="http://b.localhost:${PORT}/inner"></iframe>`);if(n==='inner')return html(r,`<script>location='${APP}frame'</script>`);
 if(n==='appstart')return html(r,`<a id=go href="http://b.localhost:${PORT}/provider?client_id=x&response_type=code&redirect_uri=${encodeURIComponent('http://a.localhost:'+PORT+'/back')}">Sign in</a> <a id=tab target=_blank href="http://b.localhost:${PORT}/provider?client_id=x&redirect_uri=${encodeURIComponent('http://a.localhost:'+PORT+'/back')}">tab</a> <a id=out href="http://b.localhost:${PORT}/elsewhere">Other site</a>`,'myapp');
 if(n==='provider')return html(r,`<script>setTimeout(()=>location='${u.searchParams.get('redirect_uri')}?code=1',300)</script>`,'provider');
 if(n==='back')return html(r,'','back in the app');
 base(q,r)});
// The shell says whether a question is open; the view may still draw the last one while it fades.
const card=async()=>{if((await st()).ask?.scheme!=='testapp')return null;const t=(await list()).find(t=>/^browsella:\/\/popover/.test(t.url));return t&&await ev(t,"!!document.querySelector('.page-dialog:not(.closing) code')")?t:null};
const press=async w=>{const t=await card();return t&&ev(t,`[...document.querySelectorAll('button')].find(b=>${w}.test(b.textContent))?.click();1`)};

if(process.argv[3]!=='app'){await start();await skipSetup(port);uiT=null;await s(400);
for(const kind of process.argv[3]?[process.argv[3]+' tab']:['first tab','later tab']){for(const way of['script','replace','meta','form','direct','hop','moves']){if(kind==='later tab')await cmd({type:'newTab'});
 await cmd({type:'navigate',input:U(way)});let shown=false;for(let k=0;k<20&&!shown;k++){await s(100);shown=!!await card()}await T(`${kind}, ${way}: asks to open the app`,()=>shown);
 if(shown){const n=opened().length;await press('/^Open/');for(let k=0;k<30&&opened().length===n;k++)await s(100);await T('   and hands it over',()=>opened().length===n+1&&opened().at(-1)===APP+way)}
 if(kind==='later tab'){await cmd({type:'close',id:(await st()).activeId});await s(300)}}}
await cmd({type:'navigate',input:U('local')});await s(900);await T('an address on this computer gets its answer',async()=>hits.at(-1)==='?code=local');
await cmd({type:'navigate',input:U('script')});await until(card);await cmd({type:'navigate',input:U('typed')});await s(600);await T('going elsewhere takes the question away',async()=>!await card());
const n=opened().length;await cmd({type:'navigate',input:U('again')});await s(1200);await T('a page that keeps asking: asks once',async()=>!!await card());await press('/Cancel|Not|Stay/');let more=0;for(let k=0;k<12;k++){await s(150);if(await card())more++}await T('   not again after a no',()=>!more&&opened().length===n);
await cmd({type:'navigate',input:U('frame')});await s(1500);await T('a frame from another site gets no question',async()=>!await card()&&opened().length===n);
await done()}
else{ // An installed app's own window. Links that leave it go to the main browser: here a stand-in that writes them down.
fs.writeFileSync(prof+'/bin/browser',`#!/bin/sh\nfor a; do case "$a" in http*) echo "$a" >> "${prof}/left";; esac; done\n`,{mode:0o755});process.env.APPIMAGE=prof+'/bin/browser';
const left=()=>{try{return fs.readFileSync(prof+'/left','utf8').trim().split('\n')}catch{return[]}};const pages=async()=>(await list()).filter(t=>/localhost/.test(t.url)).map(t=>t.url.replace(/.*:\d+/,''));
await start('--browsella-app-id=t-app','--browsella-app-url='+U('appstart'),'--browsella-app-scope='+U(''),'--browsella-app-name=t');await until(async()=>page('appstart'));await s(800);const at=async()=>(await list()).find(t=>/localhost/.test(t.url));
await ev(await at(),"document.getElementById('go').click();1");await s(1800);await T('app: a sign-in link comes back into the app',async()=>/\/back\?code=1/.test((await at()).url)&&!left().length);
await ev(await at(),`location='${U('appstart')}';1`);await s(1200);await ev(await at(),"document.getElementById('tab').click();1");await s(2000);await T('app: also one that opens a new tab: '+await pages(),async()=>(await pages()).some(p=>/^\/back\?code=1/.test(p))&&!left().length);
await ev(await page('appstart')??await at(),`location='${U('appstart')}';1`);await s(1200);await ev(await page('appstart'),"document.getElementById('out').click();1");await s(1200);await T('app: any other site opens in the browser',()=>left().length===1&&/elsewhere$/.test(left()[0]));
await done()}
