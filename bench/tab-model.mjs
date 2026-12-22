// SPDX-License-Identifier: GPL-3.0-or-later
// Random tab, group, pin, split and workspace commands for 38 s, with the rules checked after each, then a restart that must bring all of it back.
// node bench/tab-model.mjs <binary> [seed]   (run several seeds side by side, each on its own display)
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

let seed=+process.argv[3]||1;const R=n=>{seed=(seed*1103515245+12345)&0x7fffffff;return (seed>>8)%n};
await start();await skipSetup(port);uiT=null;await s(400);await cmd({type:'setRestoreTabs',enabled:true});
let n=0,log=[],faults=0,closed=0;const nm=t=>(t.url||t.pendingUrl||'').replace(/.*:\d+/,'');
const settle=async()=>{let x;for(let i=0;i<25;i++){x=await st();if(x?.tabs&&!x.tabs.some(t=>t.loading||t.pendingUrl))return x;await s(60)}return x};
const check=async(x,vis)=>{const f=[],T=x.tabs,a=act(x);if(!a){f.push('no active tab');return f}
 if(!a.pinned&&(a.workspace??0)!==(x.workspace??0))f.push(`active in ws ${a.workspace}, shown ws ${x.workspace}`);
 const gids=new Set((x.groups??[]).map(g=>g.id));const runs={},lastIn={};T.forEach(t=>{const W=t.workspace??0;let last=lastIn[W]??null;const g=t.group??null;if(g!==null){if(!gids.has(g))f.push('tab in unknown group '+g);if(t.pinned)f.push('pinned tab in group');if(g!==last)runs[g]=(runs[g]??0)+1}lastIn[W]=g});
 for(const g in runs)if(runs[g]>1)f.push(`group ${g} split in ${runs[g]} runs`);for(const g of gids)if(!runs[g])f.push('empty group '+g);
 for(const g of gids){const w=new Set(T.filter(t=>t.group===g).map(t=>t.workspace??0));if(w.size>1)f.push('group over workspaces '+g)}
 let un=false;for(const t of T){if(!t.pinned)un=true;else if(un){f.push('pinned after unpinned');break}}
 if(x.splitId!=null&&(!T.some(t=>t.id===x.splitId)||x.splitId===x.activeId))f.push('bad split '+x.splitId);
 const ids=(x.workspaces??[]).map(w=>w.id);for(const t of T)if((t.workspace??0)!==0&&ids.length&&!ids.includes(t.workspace))f.push('tab in unknown workspace '+t.workspace);
 if(vis){const L=(await list()).filter(t=>/:\d+\/p\d+/.test(t.url));for(const l of L){const v=await ev(l,'document.visibilityState+" "+innerWidth+"x"+innerHeight');const m=T.filter(t=>t.url===l.url);if(m.length!==1)continue;const want=m[0].id===x.activeId||m[0].id===x.splitId;if(String(v).startsWith('visible')!==want)f.push(`${nm(m[0])} is ${v}, wanted ${want?'visible':'hidden'}`);else if(want&&/ (\d{1,2}x|\d+x\d{1,2}$)/.test(v))f.push(`${nm(m[0])} size ${v}`)}}
 return f};
const add=async()=>{await cmd({type:'newTab'});await cmd({type:'navigate',input:U('p'+ ++n)})};
await cmd({type:'navigate',input:U('p0')});for(let i=0;i<4;i++){await add();await s(150)}
const sum=x=>x.tabs.map(t=>`${nm(t)}${t.pinned?'P':''}${t.group!=null?'g'+t.group:''}${t.workspace?'w'+t.workspace:''}${t.id===x.activeId?'*':''}${t.id===x.splitId?'/':''}`).join(' ')+' ws'+x.workspace;
const step=async i=>{let x=await settle();const T=x.tabs,H=T.filter(t=>(t.workspace??0)===x.workspace),t=H[R(H.length)]??T[0],g=(x.groups??[]).filter(g=>H.some(t=>t.group===g.id)),w=x.workspaces??[];const G=g.length?g[R(g.length)].id:null,W=w.length?w[R(w.length)].id:0;
 const ops=[[3,'newTab',add],[2,'close',{id:t.id}],[4,'activate',{id:t.id}],[2,'pin',{id:t.id,pinned:!t.pinned}],[3,'newGroup',{id:t.id}],[3,'setGroup',{id:t.id,group:R(3)?G:null}],[2,'updateGroup',G!==null&&{group:G,collapsed:!!R(2)}],[1,'ungroup',G!==null&&{group:G}],[1,'closeGroup',G!==null&&{group:G}],[2,'moveGroup',G!==null&&{group:G,to:R(T.length+1)}],[4,'moveTab',{id:t.id,to:R(T.length+1)}],[2,'duplicateTab',{id:t.id}],[2,'reopenClosedTab',{}],[1,'newWorkspace',w.length<4&&{name:'W'+i}],[3,'switchWorkspace',{id:W}],[1,'deleteWorkspace',{id:W}],[3,'moveToWorkspace',{tab:t.id,workspace:W}],[4,'splitView',{id:R(3)?t.id:null}],[2,'swapSplit',{}],[2,'cycle',{direction:R(2)?'next':'previous'}],[1,'closeOthers',R(3)===0&&{id:t.id}],[1,'closeLeft',R(2)===0&&{}]].filter(o=>o[2]);
 let k=R(ops.reduce((a,o)=>a+o[0],0));const o=ops.find(o=>(k-=o[0])<0);const before=sum(x);const name=o[1]+(typeof o[2]==='function'?'':' '+JSON.stringify(o[2]));let r;
 if(typeof o[2]==='function')await o[2]();else r=await cmd({type:o[1],...o[2]});if(T.length>14)await cmd({type:'closeOthers',id:t.id});
 x=await settle();if(!x?.tabs){console.log('NO STATE after',name,'|',before,'| exit',c.exitCode,c.signalCode);faults++;return false}
 let f=await check(x,i%2===0);if(f.length){await s(500);x=await st();f=await check(x,true)}
 if(f.length){faults++;console.log(`FAULT ${f.join('; ')}\n   ${name} (${typeof r==='string'?r.slice(0,60):''})\n   before ${before}\n   after  ${sum(x)}`)}return faults<4};
const end=Date.now()+38000;let i=0;for(;Date.now()<end;i++)if(!await step(i))break;
if(faults<4){let x=await settle();await s(1200);x=await st();const a=sum(x);cmd({type:'closeWindow'}).catch(()=>{});await Promise.race([c.done,s(6000)]);port=uiT=null;await start();await s(1500);const y=await settle();const strip=t=>t.replace(/\/( |$)/g,'$1');const b=sum(y);const onStart=!nm(act(x)).startsWith('/p');const norm=q=>{q=q.replace(/browsella:\S* ?/g,'').replace(/g\d+/g,'g').trim();return onStart?q.replace(/[*\/](?= |$)/g,'').replace(/ ws\d+$/,''):q};if(norm(a)!==norm(b)){faults++;console.log('RESTART DIFFERS\n   before',a,'\n   after ',b)}const f=await check(y,true);if(f.length){faults++;console.log('after restart:',f.join('; '),b)}}
console.log('seed',process.argv[3],i,'steps',faults,'faults');await done();
