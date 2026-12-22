// SPDX-License-Identifier: GPL-3.0-or-later
// Everyday use with real key presses: tabs, find, zoom, bookmarks, groups, then a clean restart and a kill.
// node bench/everyday.mjs <binary> [focus|clear|extensions|print|mouse]   (focus: who has the keyboard around the address bar; clear: clearing data, last time's tabs)
// Needs an X display (xvfb-run) and python3-xlib; PLAT=wayland inside a nested compositor.
import {spawn,execFileSync} from 'node:child_process'; import fs from 'node:fs'; import http from 'node:http'; import {tmpdir} from 'node:os'; import {skipSetup} from './skip-setup.mjs';
const bin=process.argv[2],s=ms=>new Promise(r=>setTimeout(r,ms));
const srv=http.createServer((q,r)=>{r.setHeader('content-type','text/html');const n=q.url.slice(1)||'root';r.end(`<title>${n}</title><body style="height:4000px"><h1>${n}</h1><p>umbrella one umbrella two umbrella</p><script>W=innerWidth</script><input id=i autofocus><a id=l href="/linked">l</a> <a id=b target=_blank href="/blank">b</a><form action="/form"><input name=q></form>`)}).listen(0,'127.0.0.1');await s(80);const P=srv.address().port,U=n=>`http://a.localhost:${P}/${n}`;
const prof=fs.mkdtempSync(tmpdir()+'/everyday-');for(const f of['filter-lists-checked','password-manager-off'])fs.writeFileSync(prof+'/'+f,'');
let c,port,uiT;const start=async(...urls)=>{fs.rmSync(prof+'/DevToolsActivePort',{force:true});c=spawn(bin,['--ozone-platform='+(process.env.PLAT??'x11'),'--password-store=basic','--user-data-dir='+prof,'--remote-debugging-port=0',...urls],{detached:true,stdio:'ignore',env:{...process.env,HOME:prof}});c.done=new Promise(r=>c.on('exit',(a,b)=>r(b??a)));for(let i=0;i<60&&!port;i++){await s(150);port=(()=>{try{return fs.readFileSync(prof+'/DevToolsActivePort','utf8').split('\n')[0]}catch{}})()}await s(1500)};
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
if(process.argv[3]==='print'){ // a print dialog must not outlive its page
  await start();await skipSetup(port);uiT=null;await s(400);await cmd({type:'navigate',input:U('first')});await s(700);
  const prints=async()=>(await list()).filter(t=>/chrome:..print/.test(t.url)).length;
  const wait=async f=>{for(let i=0;i<25;i++){if(await f())return true;await s(100)}return false};
  let shown=0,rounds=0;const how=['command','page close','page print+close'];
  for(let k=0;k<9;k++){try{await cmd({type:'newTab'});await s(300);await cmd({type:'navigate',input:U('t'+k)});await s(500);
   const p=await page('t'+k);if(k%3===2)ev(p,'setTimeout(print,20),1');else await cmd({type:'print'});
   if(await wait(async()=>await prints()>0))shown++;await s([50,400,900][k%3]);
   const id=act(await st()).id;if(k%3===1)ev(p,'window.close(),1');cmd({type:'close',id}).catch(()=>{});await s(700);rounds++;if((await st()).tabs?.length!==1)throw Error('tabs '+(await st()).tabs?.length)}catch(e){console.log('FAIL round',k,String(e).slice(0,80),'exit',c.exitCode,c.signalCode);bad++;break}}
  await T('later tabs print, and close while printing',async()=>rounds===9&&shown===9);
  rounds=shown=0;for(let k=0;k<4;k++){try{const p=await page('first');await ev(p,`window.w=open('/pop${k}','','width=400,height=300'),1`);await s(900);
   const q=await page('pop'+k);if(!q)throw Error('no pop-up');ev(q,k%2?'setTimeout(()=>{print();close()},20),1':'setTimeout(print,20),1');if(await wait(async()=>await prints()>0))shown++;await s(400);
   ev(p,'w.close(),1');await s(900);rounds++;if(await page('pop'+k))console.log('pop-up',k,'still open')}catch(e){console.log('FAIL pop-up',k,String(e).slice(0,80),'exit',c.exitCode,c.signalCode);bad++;break}}
  await T('so do pop-ups',async()=>rounds===4&&shown===4);
  await cmd({type:'newTab'});await s(300);await cmd({type:'navigate',input:U('last')});await s(500);await cmd({type:'print'});await wait(async()=>await prints()>0);await cmd({type:'closeWindow'});await Promise.race([c.done,s(6000)]);if(c.exitCode!==0){bad++;console.log('FAIL quit while printing',c.exitCode,c.signalCode)}await done();
}
if(process.argv[3]==='extensions'){ // every tab, the right active one, and pages asked for while blocking rules load
  await start();await skipSetup(port);uiT=null;await s(400);await cmd({type:'setRestoreTabs',enabled:true});
  await cmd({type:'navigate',input:U('first')});await s(500);await cmd({type:'newTab'});await s(400);await cmd({type:'navigate',input:U('second')});await s(700);
  await cmd({type:'addExtension',dir:new URL('./probe-extension',import.meta.url).pathname});await s(500);await cmd({type:'closeWindow'});await Promise.race([c.done,s(5000)]);port=uiT=null;await start();
  const dir=(await cmd({type:'lists'})).extensions?.[0]?.dir;
  await T('restored page loads',async()=>{const p=await page('second');return p&&await ev(p,"document.body?.innerText.length>9&&document.documentElement.dataset.cs==='yes'")});
  const popup=async()=>(await list()).find(t=>/popup.html/.test(t.url));
  const says=(what,want)=>T(what,async()=>{const p=await popup();return p&&await ev(p,'document.body.dataset.q')===want});
  const shut=async()=>{const p=await popup();if(p)await ev(p,'b.click()');await T('pop-up closes',async()=>!await popup())};
  await cmd({type:'openExtensionPopup',dir});await says('pop-up knows the second tab','/second');await T('pop-up fits its page',async()=>{const p=await popup();return p&&await ev(p,'innerHeight<200')});await shut();
  await cmd({type:'activate',id:(await st()).tabs[0].id});await s(500);await cmd({type:'openExtensionPopup',dir});await says('pop-up knows the first tab','/first');await shut();
  const sw=async x=>ev((await list()).find(t=>/browsella-worker/.test(t.url)),x);
  const paths=f=>`chrome.tabs.query(${f}).then(l=>l.map(t=>new URL(t.url).pathname).join())`;
  await cmd({type:'openExtensionPopup',dir});await s(600);await shut();
  await T('worker lists both',async()=>await sw(paths('{}'))==='/first,/second');
  await T('worker filters by address',async()=>await sw(paths("{url:'http://*.localhost/sec*'}"))==='/second');
  await T('script runs in a later tab',async()=>await sw("chrome.tabs.query({url:'*://*/second'}).then(([t])=>chrome.scripting.executeScript({target:{tabId:t.id},func:()=>document.title})).then(r=>r[0].result)")==='second');
  await T('worker downloads under its own name',async()=>/^complete .*\/own( \(\d+\))?\.txt$/.test(await sw(`chrome.downloads.download({url:'${U('saved')}',filename:'sub/own.txt'}).then(async id=>{await new Promise(r=>setTimeout(r,800));const [d]=await chrome.downloads.search({id});return d.state+' '+d.filename})`)));
  await T('worker cannot save outside Downloads or read files',async()=>await sw(`Promise.all([['${U('saved')}','../out.txt'],['file:///etc/hostname','h.txt'],['javascript:1','j.js']].map(([url,filename])=>chrome.downloads.download({url,filename}).then(()=>'saved',e=>e.message))).then(String)`)==='Invalid filename,Invalid URL,Invalid URL');
  await sw("chrome.tabs.query({url:'*://*/second'}).then(([t])=>chrome.tabs.remove(t.id))");
  await T('extension closes a later tab',async()=>(await st()).tabs?.length===1);
  await cmd({type:'removeExtension',dir});await done();
}
await start();await skipSetup(port);uiT=null;await s(500);key(S);await s(300); // a nested KWin loses the very first simulated key
await cmd({type:'setRestoreTabs',enabled:true});
await cmd({type:'navigate',input:U('first')});await T('go from the start page to a site',async()=>act(await st())?.url===U('first'));
await cmd({type:'navigate',input:U('second')});await T('second page, Back possible',async()=>{const x=await st();return act(x)?.url===U('second')&&x.canGoBack});
key(A+'+Left');await T('Alt+Left goes back',async()=>{const x=await st();return act(x)?.url===U('first')&&x.canGoForward});
key(A+'+Right');await T('Alt+Right goes forward',async()=>act(await st())?.url===U('second'));
key(C+'+t');await T('Ctrl+T opens a tab',async()=>(await st()).tabs.length===2);await s(500);
key(...'a.localhost'.split('').map(k=>k==='.'?'period':k),S+'+semicolon',...String(P),'slash',...'typed','Return');await T('typing in the new tab goes to the address',async()=>act(await st())?.url===U('typed'));
key(C+'+l');await s(200);key(...'zq');await s(400);key('Escape','Escape');await T('Escape puts the address back',async()=>(await ev(uiT,"[...document.querySelectorAll('input')].map(i=>i.value).join()"))?.includes('/typed'));
if(process.argv[3]==='focus'){
key(C+'+l');await s(300);key(...'zq');await s(400);key('Escape');await s(300);
key('Escape');await s(400);await T('second Escape: page has the keyboard',async()=>ev(await page('typed'),'document.hasFocus()'));
key(C+'+l');await s(500);await ev(await page('typed'),"document.getElementById('b').click()");await T('a tab opens while the address bar is in use',async()=>(await st()).tabs.length===3);await s(800);
key(...'keep');await s(400);key('Escape','Escape');await s(300);key(C+'+Tab');await T('Ctrl+Tab works then',async()=>!act(await st())?.url.endsWith('/blank'));
key(C+'+l');await s(400);key(C+'+Tab');await s(700);const a0=(await st()).activeId;key(C+'+Tab');await T('Ctrl+Tab again',async()=>(await st()).activeId!==a0);
key(C+'+l');await s(400);const n0=(await st()).tabs.length;key(C+'+w');await T('Ctrl+W from the address bar',async()=>(await st()).tabs.length===n0-1);await s(500);key(C+'+t');await T('Ctrl+T after that',async()=>(await st()).tabs.length===n0);
await cmd({type:'activate',id:(await st()).tabs[0].id});await s(500);await cmd({type:'newTab'});await cmd({type:'navigate',input:U('hurry')});await s(1500);await T('an address given to a tab still opening: full width at once',async()=>await ev(await page('hurry'),'W===innerWidth&&scrollY===0'));
{const old=(await st()).activeId;await cmd({type:'newTab'});await cmd({type:'focusPage',id:old});await T('a late "keyboard to the page" stays on the new tab',async()=>(await st()).activeId!==old)}
await done()}
if(process.argv[3]==='mouse'){
// steps: 'x,y' moves (page coordinates), '+n'/'-n' presses and releases a button, '+Key'/'-Key' a key, 'w' waits
const at={x:0,y:0},m=(...a)=>execFileSync('python3',['-c',`import sys,time;from Xlib import display,X,XK;from Xlib.ext import xtest;d=display.Display()
ox,oy=int(sys.argv[1]),int(sys.argv[2])
for c in sys.argv[3:]:
  if c=='w': time.sleep(.25)
  elif c[0] in '+-' and ',' not in c:
    n=c[1:];b=n.isdigit();xtest.fake_input(d,(X.ButtonPress if c[0]=='+' else X.ButtonRelease) if b else (X.KeyPress if c[0]=='+' else X.KeyRelease),detail=int(n) if b else d.keysym_to_keycode(XK.string_to_keysym(n)))
  else:
    x,y=map(int,c.split(','));xtest.fake_input(d,X.MotionNotify,x=ox+x,y=oy+y)
  d.sync();time.sleep(.08)`,String(at.x),String(at.y),...a]);
const drag=(x0,y0,x1,y1)=>m(`${x0},${y0}`,'w','+1','w',...Array.from({length:14},(_,i)=>`${Math.round(x0+(x1-x0)*(i+1)/14)},${Math.round(y0+(y1-y0)*(i+1)/14)}`),`${x1+2},${y1}`,`${x1+3},${y1+1}`,'w','w','-1'); // a drop counts only after a move within its target
for(const kind of['first','later']){
await cmd({type:'activate',id:(await st()).tabs[kind==='first'?0:1].id});await s(400);await cmd({type:'navigate',input:U(kind+'0')});await s(600);await cmd({type:'navigate',input:U(kind)});await s(800);
const id=(await st()).activeId,p=await page(kind);await ev(p,"addEventListener('mousemove',e=>window.at=[e.clientX,e.clientY]);for(const a of document.links)a.remove();document.body.insertAdjacentHTML('beforeend','<a id=go href=/target style=\"position:absolute;left:40px;top:200px\">go here</a><a id=bad href=file:///etc/hostname style=\"position:absolute;left:40px;top:260px\">a file</a>');1");
at.x=at.y=0;m('700,500','w','702,500','w');const seen=await ev(p,'window.at');at.x=702-seen[0];at.y=500-seen[1];
const n=(await st()).tabs.length,shut=async()=>{for(const t of(await st()).tabs.filter(t=>t.url===U('target')))await cmd({type:'close',id:t.id});await cmd({type:'activate',id});await s(900)}; // the same address twice within 750 ms counts as one
m('60,210','+2','-2');await T(kind+': middle click opens a tab behind',async()=>{const x=await st();return x.tabs.length===n+1&&x.activeId===id&&x.tabs.some(t=>t.url===U('target'))});await shut();
m('60,210','+Control_L','+Shift_L','+1','-1','-Shift_L','-Control_L');await T(kind+': Ctrl+Shift+click opens a tab in front',async()=>{const x=await st();return x.tabs.length===n+1&&act(x)?.url===U('target')&&x.tabs.some(t=>t.id===id&&t.url===U(kind))});await shut();
drag(60,210,130,-72);await T(kind+': a link dropped on the tabs opens in front',async()=>{const x=await st();return x.tabs.length===n+1&&act(x).url===U('target')});await shut();
drag(60,270,130,-72);await s(900);await T(kind+': a dropped file link does not',async()=>(await st()).tabs.length===n);
m('700,400','+8','-8');await T(kind+': mouse Back button',async()=>act(await st())?.url===U(kind+'0'));m('+9','-9');await T(kind+': mouse Forward button',async()=>act(await st())?.url===U(kind));}
await done()}
if(process.argv[3]==='clear'){
const other=n=>`http://b.localhost:${P}/${n}`,put="localStorage.k='1';document.cookie='k=1;max-age=9999';new Promise(r=>{const q=indexedDB.open('d',1);q.onupgradeneeded=()=>q.result.createObjectStore('s');q.onsuccess=()=>{q.result.close();r(1)}})",
  has="indexedDB.databases().then(d=>[localStorage.k??'-',document.cookie||'-',d.length].join())";
await ev(await page('typed'),put);await cmd({type:'newTab'});await s(500);await cmd({type:'navigate',input:other('stored')});await T('second site open',async()=>page('stored'));await s(400);await ev(await page('stored'),put);
console.log('     before:',await ev(await page('typed'),has),await ev(await page('stored'),has));await cmd({type:'closeActive'});await T('closed',async()=>(await st()).tabs.length===2);
await ev(uiT,"localStorage.keepme='1'");await cmd({type:'clearBrowsingData'});await s(1000);
await T('open site: storage, cookies and databases gone',async()=>await ev(await page('typed'),has)==='-,-,0');
await T('history and closed tabs gone',async()=>(await cmd({type:'lists'})).history.length===0&&!(await st()).canReopenClosed);
await T("Browsella's own settings kept",async()=>await ev(uiT,'localStorage.keepme')==='1');
await cmd({type:'navigate',input:other('again')});await T('closed site: gone too',async()=>{const q=await page('again');return q&&await ev(q,has)==='-,-,0'});
await cmd({type:'setRestoreTabs',enabled:false});await s(1200);await cmd({type:'closeWindow'});await Promise.race([c.done,s(6000)]);port=uiT=null;await start();
await T('reopening tabs is off: one start page',async()=>{const y=await st();return y.tabs.length===1&&y.tabs[0].url.startsWith('browsella:')&&y.canReopenClosed});
key(C+'+'+S+'+t');await T('Ctrl+Shift+T: the first of last time',async()=>(await st()).tabs.some(t=>t.url===U('second')));key(C+'+'+S+'+t');await T('and the next',async()=>(await st()).tabs.some(t=>t.url===other('again')));
await done()}
key(C+'+plus');await T('Ctrl++ zooms in',async()=>(await st()).zoomPercent>100);key(C+'+0');await T('Ctrl+0 resets the zoom',async()=>(await st()).zoomPercent===100);
key(C+'+d');await T('Ctrl+D bookmarks',async()=>(await cmd({type:'lists'})).bookmarks.some(b=>b.url===U('typed')));
key('Escape');await s(200);
key(C+'+f');await s(500);key(...'umbrella');await T('find counts 3 matches',async()=>(await st()).findMatches?.count===3||JSON.stringify((await st()).findMatches)?.includes('3'));key('Escape');await s(200);
await ev(await page('typed'),"document.getElementById('b').click()");await T('a new-tab link opens a tab beside',async()=>(await st()).tabs.length===3);
key(C+'+Tab');await s(300);const a1=(await st()).activeId;key(C+'+'+S+'+Tab');await T('Ctrl+Tab and back',async()=>(await st()).activeId!==a1);
const n=(await st()).tabs.length;key(C+'+w');await T('Ctrl+W closes one',async()=>(await st()).tabs.length===n-1);key(C+'+'+S+'+t');await T('Ctrl+Shift+T brings it back',async()=>(await st()).tabs.length===n);
let x=await st();await cmd({type:'pin',id:x.tabs.at(-1).id,pinned:true});await T('pinned tab moves first',async()=>(await st()).tabs[0].pinned);
x=await st();await cmd({type:'duplicateTab',id:x.tabs[1].id});await T('duplicate',async()=>(await st()).tabs.length===n+1);
x=await st();await cmd({type:'newGroup',id:x.tabs[1].id});await T('group',async()=>(await st()).groups.length===1);
await cmd({type:'newWorkspace',name:'Work'});await T('new workspace shows',async()=>{const y=await st();return y.workspaces.length>=1&&y.workspace!==0});await cmd({type:'switchWorkspace',id:0});await T('back to main',async()=>(await st()).workspace===0);
key(C+'+b');await s(700);await T('sidebar opens without losing the page',async()=>(await st()).tabs.length>=n+1);key(C+'+b');await s(500);
const before=(await st()).tabs.map(t=>t.url).filter(u=>!u.startsWith('browsella:')).sort().join();await s(1200);
await cmd({type:'closeWindow'});let r=await Promise.race([c.done,s(6000).then(()=>'did not quit')]);console.log(r===0?'PASS':'FAIL','quits cleanly',r);if(r!==0){bad++;try{process.kill(-c.pid,'SIGKILL')}catch{}}
port=uiT=null;await start();await T('restart: same tabs',async()=>(await st()).tabs.map(t=>t.url).filter(u=>!u.startsWith('browsella:')).sort().join()===before);await T('restart: pin, group, workspace, bookmark kept',async()=>{const y=await st(),l=await cmd({type:'lists'});return y.tabs[0].pinned&&y.groups.length===1&&y.workspaces.length>=1&&l.bookmarks.length===1});
await cmd({type:'navigate',input:U('late')});await T('navigates after restart',async()=>act(await st())?.url===U('late'));await s(2500);const b2=(await st()).tabs.map(t=>t.url).filter(u=>!u.startsWith('browsella:')).sort().join();
process.kill(-c.pid,'SIGKILL');await c.done;await s(500);port=uiT=null;await start();await T('killed: tabs come back',async()=>(await st()).tabs.map(t=>t.url).filter(u=>!u.startsWith('browsella:')).sort().join()===b2);
await done();
