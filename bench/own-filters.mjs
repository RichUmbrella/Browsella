// SPDX-License-Identifier: GPL-3.0-or-later
// Own hiding rules and the blocker's switch work from the next page load, in both kinds of tab and on a new site, without a restart.
// node bench/own-filters.mjs <binary>   (needs an X display: xvfb-run)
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

const shot=n=>execFileSync('import',['-window','root',process.env.TMPDIR+'/'+n+'.png']);

const click=(x,y)=>execFileSync('python3',['-c',`import sys,time;from Xlib import display,X;from Xlib.ext import xtest;d=display.Display();xtest.fake_input(d,X.MotionNotify,x=int(sys.argv[1]),y=int(sys.argv[2]));d.sync();time.sleep(.1);xtest.fake_input(d,X.ButtonPress,1);d.sync();time.sleep(.05);xtest.fake_input(d,X.ButtonRelease,1);d.sync()`,String(x),String(y)]);

await start();await skipSetup(port);uiT=null;await s(400);const H=(h,n)=>U(n).replace('a.localhost',h);const id=async i=>(await st()).tabs[i].id;
const ok=(n,got,w)=>T(n,()=>got===JSON.stringify({class:w,id:w}));
const hidden=async n=>{const P=await page(n);return ev(P,"(async()=>{const o={};for(const[k,set]of[['class',d=>d.className='adx'],['id',d=>d.id='adxid']]){const d=document.createElement('div');set(d);d.textContent='late';document.body.append(d);await new Promise(r=>setTimeout(r,250));o[k]=getComputedStyle(d).display}return JSON.stringify(o)})()")};
await cmd({type:'navigate',input:U('one')});await s(700);await cmd({type:'newTab'});await cmd({type:'navigate',input:U('two')});await s(700);
const want={'own rules':'none','on again':'none'};const see=async w=>{for(const[i,n]of[[0,'one'],[1,'two']]){await cmd({type:'activate',id:await id(i)});await cmd({type:'reload'});await s(700);await ok(w+', tab '+(i+1)+' reloaded',await hidden(n),want[w]??'block')}
 await cmd({type:'newTab'});await cmd({type:'navigate',input:H(w.replace(/\W/g,'')+'.localhost','new')});await s(900);await ok(w+', new tab on a new site',await hidden('new'),want[w]??'block');await cmd({type:'close',id:act(await st()).id});await s(300)};
await see('at first');await cmd({type:'setCustomFilters',text:'##.adx\n###adxid\n'});await s(300);await see('own rules');await cmd({type:'setBlocking',enabled:false});await s(300);await see('blocker off');await cmd({type:'setBlocking',enabled:true});await s(300);await see('on again');await cmd({type:'setCustomFilters',text:''});await s(300);await see('rules removed');
await done();