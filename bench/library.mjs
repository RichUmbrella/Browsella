// SPDX-License-Identifier: GPL-3.0-or-later
// Bookmarks, history and workspaces across a restart; page fullscreen in both kinds of tab.
// node bench/library.mjs <binary> [lists|workspaces|fullscreen]   (needs an X display; fullscreen needs a window manager: PLAT=wayland in a nested KWin)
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

const pth=u=>u.replace(/.*:\d+/,'');const now=async()=>act(await st());const names=async()=>((await st()).tabs??[]).map(t=>pth(t.url)).join(' ');
const go=async(n,ms=500)=>{await cmd({type:'navigate',input:U(n)});await s(ms)};const tab=async n=>{await cmd({type:'newTab'});await s(150);await go(n);return(await now()).id};
const again=async()=>{const p=c.done;process.kill(c.pid,'SIGTERM');await Promise.race([p,s(6000)]);try{process.kill(-c.pid,'SIGKILL')}catch{};await s(300);port=null;uiT=null;await start();await s(500)};
await start();await skipSetup(port);uiT=null;await s(400);
const mode=process.argv[3]??'lists';
if(mode==='lists'){
const L=()=>cmd({type:'lists'});const marks=async()=>((await L()).bookmarks??[]).map(b=>(b.folder?b.folder+'/':'')+b.title).join(' ');
for(const n of['a','b','c','d'])await cmd({type:'toggleBookmark',url:U(n),title:n});await T('four bookmarks: '+await marks(),async()=>await marks()==='a b c d');
await cmd({type:'editBookmark',url:U('b'),folder:'F'});await cmd({type:'editBookmark',url:U('d'),folder:'F'});await cmd({type:'moveBookmark',url:U('d'),by:-1});await T('move inside a folder: '+await marks(),async()=>(await marks()).replace(/[ac] ?/g,'').trim()==='F/d F/b');
await cmd({type:'moveBookmark',url:U('c'),by:-1});await T('move outside it: '+await marks(),async()=>{const m=await marks();return m.indexOf('c')<m.indexOf('a')});
await T('the top one stays on top',async()=>!!(await cmd({type:'moveBookmark',url:U('c'),by:-1})).error);
await cmd({type:'editBookmark',url:U('a'),title:'<b>x</b> \u202e ü'});await cmd({type:'editBookmark',url:U('c'),title:'   '});await T('odd titles: '+await marks(),async()=>/<b>x<\/b>/.test(await marks())&&/(^| )c /.test(await marks()));
const m0=await marks();
for(const n of['h1','h2','h3','h2'])await go(n,600);const hist=async()=>((await L()).history??[]).map(v=>pth(v.url)).join(' ');
await cmd({type:'deleteHistory',urls:[U('h2')]});await s(200);await T('one entry deleted: '+await hist(),async()=>!/h2/.test(await hist())&&/h1/.test(await hist()));
const many=Array.from({length:200},(_,i)=>U('m'+i));const r=await cmd({type:'deleteHistory',urls:[U('h1'),...many]});await T('200 selected at once: '+(r.error??'ok'),async()=>!/h1/.test(await hist()));
const id=await tab('gone1');await cmd({type:'close',id});await s(300);await cmd({type:'deleteHistory',urls:[U('gone1')]});await cmd({type:'reopenClosedTab'});await s(500);await T('a deleted page is not reopened either',async()=>!/gone1/.test(await names()));
await again();await T('bookmarks survive a restart',async()=>await marks()===m0);await T('deleted history stays deleted: '+await hist(),async()=>!/h2/.test(await hist()));
await cmd({type:'clearHistory'});await s(300);await T('clear: '+JSON.stringify(await hist()),async()=>!/\/h/.test(await hist()));const raw=()=>fs.readFileSync(prof+'/browsella-session.json','utf8');await s(1500);await T('and gone from the file',()=>!/\/h3|\/h2|\/gone1"/.test(raw().replace(/"saved_tab_urls":\[[^\]]*\]/,'')));
}
if(mode==='workspaces'){
await cmd({type:'setRestoreTabs',enabled:true});const ws=async()=>{const x=await st();return(x.workspaces??[]).map(w=>w.id+':'+w.name).join(' ')+' | here '+x.workspace+' | '+x.tabs.map(t=>pth(t.url)).join(' ')+' | on '+pth(act(x)?.url??'?')};
await go('m1');const m2=await tab('m2');await cmd({type:'newWorkspace',name:'Work'});await s(500);await go('w1');const w2=await tab('w2');await T('two tabs in the new one',async()=>/here 1 .*w1 \/w2 \| on \/w2$/.test(await ws()));
await cmd({type:'switchWorkspace',id:0});await s(400);await T('main shows its own tab',async()=>/m[12]$/.test((await now()).url));
await cmd({type:'moveToWorkspace',tab:m2,workspace:1});await s(400);await T('stays in main',async()=>/m1$/.test((await now()).url));
await cmd({type:'renameWorkspace',id:1,name:'  Jobs  '});await T('renamed',async()=>/1:Jobs/.test(await ws()));
await cmd({type:'switchWorkspace',id:1});await s(300);for(let k=0;k<3;k++){const x=await now();await cmd({type:'close',id:x.id});await s(350)}await T('its last tab closed: a start page, same workspace',async()=>/here 1 .*start\/$/.test(await ws()));
await cmd({type:'reopenClosedTab'});await s(600);await T('a closed tab reopens where it was',async()=>/here 1 .* on \/w2$/.test(await ws()));
await cmd({type:'switchWorkspace',id:1});await s(300);await tab('w5');const before=await ws();await s(3000);await again();await T('tabs, names and workspace are back after a restart',async()=>await ws()===before.replace(' browsella://start/',''));
await cmd({type:'deleteWorkspace',id:1});await s(500);await T('no tab lost, main shown',async()=>{const x=await st();return !(x.workspaces??[]).length&&/w5/.test(await names())&&!!act(x)});
await go('still',500);await T('the page still answers',async()=>/still$/.test((await now()).url)&&await ev(await page('still'),'document.visibilityState')==='visible');
}
if(mode==='fullscreen'){
key('Shift_L');await s(300);const full=async n=>{const p=await page(n);return ev(p,"[!!document.fullscreenElement,innerWidth,innerHeight].join()")};
for(const kind of['first','later']){const n='f'+kind;if(kind==='later')await tab(n);else await go(n);const p=await page(n);const w0=await full(n);
 await ev(p,"document.documentElement.requestFullscreen()");await s(900);await T(kind+' fullscreen fills the screen: '+w0+' -> '+await full(n),async()=>/^true/.test(await full(n)));
 key('Escape');await s(900);await T('   Escape leaves it: '+await full(n),async()=>await full(n)===w0);
 await ev(p,"document.documentElement.requestFullscreen()");await s(800);await ev(p,"document.exitFullscreen()");await s(800);await T('   the page can leave it',async()=>await full(n)===w0);
 await ev(p,"document.documentElement.requestFullscreen()");await s(800);await ev(p,"location.href='/x"+kind+"'");await s(1100);await T('   leaving the page ends it: '+await full('x'+kind),async()=>await full('x'+kind)===w0.replace('true','false'));
 const q=await page('x'+kind);await ev(q,"document.documentElement.requestFullscreen()");await s(800);await cmd({type:'newTab'});await s(900);const nt=(await now()).id;await go('n'+kind);await T('   another tab ends it: '+await full('n'+kind),async()=>/^false/.test(await full('n'+kind))&&+(await full('n'+kind)).split(',')[2]<900);
 const f=await tab('c'+kind);await ev(await page('c'+kind),"document.documentElement.requestFullscreen()");await s(800);await cmd({type:'close',id:f});await s(900);const left=(await now()).url.split('/').pop();await T('   closing the tab ends it: '+await full(left),async()=>/^false/.test(await full(left))&&+(await full(left)).split(',')[2]<900)}
}
await done();
