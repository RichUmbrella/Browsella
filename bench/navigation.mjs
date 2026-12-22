// SPDX-License-Identifier: GPL-3.0-or-later
// Going places: back, forward, script-made addresses, broken and stalled pages, redirect loops, PDF, and reloading a sent form.
// node bench/navigation.mjs <binary> [first|later]   (needs an X display: xvfb-run)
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

let down=false,posts=0;const base=srv.listeners('request')[0];srv.removeAllListeners('request');srv.on('request',(q,r)=>{const u=new URL(q.url,'http://x'),n=u.pathname.slice(1);
 if(n==='flaky'&&down)return q.socket.destroy();if(n==='loop'){r.statusCode=302;r.setHeader('location','/loop');return r.end()}
 if(n==='doc.pdf'){r.setHeader('content-type','application/pdf');return r.end("%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF")}
 if(n==='posted'){posts++;r.setHeader('content-type','text/html');return r.end('<title>posted '+posts+'</title>posted '+posts)}
 if(n==='nocontent'){r.statusCode=204;return r.end()}
 if(n==='stall'){r.setHeader('content-type','text/html');r.write('<title>stall</title>half');return}
 if(n==='404'){r.statusCode=404;r.setHeader('content-type','text/html');return r.end('<title>nf</title>own 404 page')}
 base(q,r)});
const tabNow=async()=>act(await st());const path=t=>t.url.replace(/.*:\d+/,'');const go=async(n,ms=700)=>{await cmd({type:'navigate',input:U(n)});await s(ms);return tabNow()};const run=async(n,x)=>ev((await page(n)),x);
await start();await skipSetup(port);uiT=null;await s(400);
for(const kind of process.argv[3]?[process.argv[3]]:['first','later']){if(kind==='later')await cmd({type:'newTab'});
 await go('one');await go('two');await cmd({type:'back'});await s(500);await T(kind+': back',async()=>path(await tabNow())==='/one');await cmd({type:'forward'});await s(500);await T('forward',async()=>path(await tabNow())==='/two');
 await run('two',"history.pushState({},'','/pushed');document.title='pushed'");await s(400);await T('pushState shows in the address: '+path(await tabNow()),async()=>path(await tabNow())==='/pushed'&&(await tabNow()).title==='pushed');await cmd({type:'back'});await s(400);await T('back undoes it',async()=>path(await tabNow())==='/two');
 await run('two',"location.hash='x'");await s(300);await T('hash',async()=>path(await tabNow())==='/two#x');
 down=true;let t=await go('flaky',1200);await T('broken connection: address kept, failed',()=>t.failed&&/flaky/.test(t.failedUrl??t.url));down=false;await cmd({type:'reload'});await s(900);t=await tabNow();await T('reload recovers: '+path(t),()=>!t.failed&&path(t)==='/flaky');await cmd({type:'back'});await s(600);await T('back past the failure: '+path(await tabNow()),async()=>/^\/two/.test(path(await tabNow())));
 t=await go('loop',1500);await T('redirect loop: '+t.failed+' '+(t.failedUrl??t.url).replace(/.*:\d+/,''),()=>t.failed&&!t.loading);
 t=await go('404');await T("a site's own 404 page is shown",async()=>!t.failed&&/own 404/.test(await run('404','document.body.innerText')));
 await go('one');t=await go('nocontent',900);await T('204 stays: '+path(t)+' pending '+t.pendingUrl,()=>path(t)==='/one'&&!t.loading&&!t.pendingUrl);
 await go('stall',500);t=await tabNow();await T('stalled page loads on: '+t.loading,()=>t.loading);await cmd({type:'stop'});await s(400);t=await tabNow();await T('stop',()=>!t.loading&&path(t)==='/stall');
 await go('one');await run('one',"document.querySelector('form').method='post';document.querySelector('form').action='/posted';document.querySelector('form').submit()");await s(700);t=await tabNow();const p0=posts;await cmd({type:'reload'});await s(900);const x=await st();await T('reload after a form asks first',()=>x.ask?.type==='repost'&&posts===p0);if(x.ask){await cmd({type:'answer',id:x.ask.id,ok:true,text:'',item:0});await s(700);await T('   and sends it once after a yes',()=>posts===p0+1)}
 t=await go('doc.pdf',1800);await T('PDF: '+t.title+' '+path(t),async()=>path(t)==='/doc.pdf'&&!t.failed);
 await cmd({type:'navigate',input:'http://nothing.invalid/x'});await s(1200);t=await tabNow();await T('unknown site: '+t.failedUrl,()=>t.failed&&/nothing\.invalid/.test(t.failedUrl));
}
await done();
