// SPDX-License-Identifier: GPL-3.0-or-later
// The picture-in-picture card: by command, by leaving a playing video, and gone when its tab is back or closed.
// node bench/video-card.mjs <binary>   (needs an X display: xvfb-run; ffmpeg)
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

execFileSync('ffmpeg',['-loglevel','error','-f','lavfi','-i','testsrc=size=320x180:rate=25:duration=6','-f','lavfi','-i','sine=440:duration=6','-c:v','libvpx','-b:v','300k','-c:a','libopus',prof+'/clip.webm']);const clip=fs.readFileSync(prof+'/clip.webm');const vid=`<title>vid</title><h1>vid</h1><video id=v muted loop autoplay playsinline src="/clip.webm"></video>`;
const hits=[];const base=srv.listeners('request')[0];srv.removeAllListeners('request');srv.on('request',(q,r)=>{if(/pwned|\/x$/.test(q.url))hits.push(q.url);const n=q.url.slice(1);if(n==='clip.webm'){r.setHeader('content-type','video/webm');r.setHeader('content-length',clip.length);return r.end(clip)}if(/^vid/.test(n)){r.setHeader('content-type','text/html');return r.end(vid)}base(q,r)});
const rd=async()=>(await list()).find(t=>t.url.startsWith('browsella://reader'));const text=async()=>{const r=await rd();return r?ev(r,'document.body.innerText'):null};
await start();await skipSetup(port);uiT=null;await s(400);

const cards=async()=>(await list()).filter(t=>/^about:blank/.test(t.url));const playing=async()=>{const c=(await cards())[0];return c&&ev(c,"(async()=>{const v=document.querySelector('video');if(!v)return'no video';const a=v.currentTime;await new Promise(r=>setTimeout(r,500));return v.videoWidth+'x'+v.videoHeight+' '+(v.currentTime>a?'runs':'stands')})()")};
for(const kind of['first tab','later tab']){if(kind==='later tab')await cmd({type:'newTab'});
 await cmd({type:'navigate',input:U('vid')});await s(1500);const id=(await st()).activeId;await cmd({type:'pictureInPicture'});await s(1500);await T(kind+': card plays: '+await playing(),async()=>/320x180 runs/.test(await playing()));
 await cmd({type:'pictureInPicture'});await s(700);await T('again: gone',async()=>!(await cards()).length);
 await cmd({type:'newTab'});await s(1800);await T('leaving a playing video opens it: '+await playing(),async()=>/runs/.test(await playing()));const n=(await st()).activeId;
 await cmd({type:'navigate',input:U('typed')});await s(900);await T('page typed into beside it',async()=>{await ev(await page('typed'),"document.getElementById('i').focus();1");key('h','i');await s(200);return await ev(await page('typed'),"document.getElementById('i').value")==='hi'});
 await cmd({type:'activate',id});await s(900);await T('back on its tab: gone',async()=>!(await cards()).length);
 await cmd({type:'activate',id:n});await s(1500);await cmd({type:'close',id:n});await s(800)}
const v=(await st()).activeId;await cmd({type:'newTab'});await s(1500);await cmd({type:'close',id:v});await s(1000);await T('closing the video tab closes the card',async()=>!(await cards()).length);
await done();
