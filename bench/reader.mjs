// SPDX-License-Identifier: GPL-3.0-or-later
// Reader view: opens, holds the keyboard, closes with Escape, its tab or a new address; a hostile article runs nothing.
// node bench/reader.mjs <binary>   (needs an X display: xvfb-run)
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

const art=`<title>Long read</title><body><nav>menu menu</nav><article><h1>Long read</h1>${Array.from({length:14},(_,k)=>`<p>Paragraph ${k} has enough words in it to be taken for the real text of an article, with commas, full stops, and so on. It goes on for a while longer.</p>`).join('')}<p>HOSTILE</p><p>end marker</p></article><script>document.title='Long read'</script>`;
const nasty=`<img src=x onerror="fetch('/pwned?img');parent.X=1"><svg onload="fetch('/pwned?svg')"></svg><a id=j href="javascript:fetch('/pwned?js')">jslink</a><iframe srcdoc="<script>fetch('http://a.localhost/pwned?frame')</scr`+`ipt>"></iframe><style>body{display:none!important}</style><form action="/pwned?form"><input name=password type=password><button>go</button></form><math><mtext><table><mglyph><style><img src=x onerror="fetch('/pwned?mxss')"></style></mglyph></table></mtext></math><meta http-equiv=refresh content="60;url=/pwned?meta"><base href="http://evil.localhost/">`;
const hits=[];const base=srv.listeners('request')[0];srv.removeAllListeners('request');srv.on('request',(q,r)=>{if(/pwned|\/x$/.test(q.url))hits.push(q.url);const n=q.url.slice(1);if(/^(art|bad)/.test(n)){r.setHeader('content-type','text/html');return r.end(n[0]==='a'?art.replace('HOSTILE',''):art.replace('HOSTILE',nasty))}base(q,r)});
const rd=async()=>(await list()).find(t=>t.url.startsWith('browsella://reader'));const text=async()=>{const r=await rd();return r?ev(r,'document.body.innerText'):null};
await start();await skipSetup(port);uiT=null;await s(400);

for(const kind of['first tab','later tab']){if(kind==='later tab')await cmd({type:'newTab'});
 await cmd({type:'navigate',input:U('art')});await s(1200);await cmd({type:'openReader'});await s(1200);await T(kind+': reader shows the article',async()=>/end marker/.test(await text())&&!/menu menu/.test(await text()));
 const id=(await st()).activeId;await T('state says so',async()=>(await st()).readerOpenTab===id);
 await cmd({type:'newTab'});await s(700);await T('another tab: reader still there, not in the way',async()=>(await st()).activeId!==id);await cmd({type:'close',id:(await st()).activeId});await s(600);await cmd({type:'activate',id});await s(400);
 key('Escape');await s(500);await T('Escape closes it',async()=>!(await st()).readerOpenTab&&!await rd());
 if((await st()).readerOpenTab){await cmd({type:'openReader'});await s(400)}await cmd({type:'openReader'});await s(900);key('Escape');await s(500);await T('Escape without a tab change',async()=>!(await rd()));await cmd({type:'openReader'});await s(900);await cmd({type:'navigate',input:U('next')});await s(1200);await T('a new address closes it',async()=>!(await rd()));
 await cmd({type:'navigate',input:U('bad')});await s(1200);hits.length=0;await cmd({type:'openReader'});await s(1800);await T('hostile article: text shown',async()=>/end marker/.test(await text()));
 await T('nothing dangerous left in it',async()=>await ev(await rd(),"[...document.querySelectorAll('article *, main *')].every(e=>![...e.attributes].some(a=>/^on/.test(a.name)||/^javascript:/i.test(a.value))&&!/^(SCRIPT|IFRAME|FORM|INPUT|META|BASE|STYLE|OBJECT|EMBED)$/i.test(e.tagName))"));await T('nothing of it ran: '+hits,()=>!hits.length);await cmd({type:'openReader'});await s(500)}
await cmd({type:'navigate',input:U('art')});await s(900);await cmd({type:'openReader'});await s(900);await cmd({type:'close',id:(await st()).activeId});await s(900);await T('closing its tab takes it along',async()=>!(await rd())&&(await st()).tabs.length===1);
await done();
