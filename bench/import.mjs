// SPDX-License-Identifier: GPL-3.0-or-later
// Importing bookmarks, history, cookies and passwords from made-up Chrome and Firefox profiles, with a keyring that is slow to answer.
// node bench/import.mjs <binary>   (needs an X display, sqlite3, openssl)
// Your own browsers, wallet and keyring are never touched: HOME is a throwaway folder and `secret-tool` and `kwallet-query` are stand-ins.
import {spawn,execFileSync} from 'node:child_process'; import fs from 'node:fs'; import {createCipheriv,createHash,pbkdf2Sync,randomBytes} from 'node:crypto'; import {tmpdir} from 'node:os'; import {skipSetup} from './skip-setup.mjs';
const bin=process.argv[2],s=ms=>new Promise(r=>setTimeout(r,ms)),pw=()=>'t-'+randomBytes(9).toString('hex');
const prof=fs.mkdtempSync(tmpdir()+'/everyday-');fs.writeFileSync(prof+'/filter-lists-checked','');
// The other browsers' keys take 4 s, as when the wallet asks for its password first; `secret-tool` for Brave never answers.
fs.mkdirSync(prof+'/bin');fs.writeFileSync(prof+'/bin/secret-tool',`#!/bin/sh
case "$*" in *browsella*) f="${prof}/ring-$(printf %s "$*" | sed 's/.* //')"; case $1 in store) cat > "$f";; lookup) cat "$f" 2>/dev/null;; esac;;
*"application chrome"*) sleep 4; printf made-up-key;; *) exit 1;; esac
`,{mode:0o755});fs.writeFileSync(prof+'/bin/kwallet-query','#!/bin/sh\nexit 1\n',{mode:0o755});
process.env.PATH=prof+'/bin:'+process.env.PATH;process.env.DBUS_SESSION_BUS_ADDRESS='unix:path='+prof+'/no-bus';for(const k of['XDG_CONFIG_HOME','XDG_DATA_HOME','XDG_CACHE_HOME'])delete process.env[k];
const sql=(f,q)=>{fs.mkdirSync(f.replace(/\/[^/]*$/,''),{recursive:true});execFileSync('sqlite3',[f],{input:q})};
const seal=(key,host,text)=>{const k=pbkdf2Sync(key,'saltysalt',1,16,'sha1'),e=createCipheriv('aes-128-cbc',k,Buffer.alloc(16,' '));return"X'"+Buffer.concat([Buffer.from(key==='peanuts'?'v10':'v11'),e.update(Buffer.concat([host?createHash('sha256').update(host).digest():Buffer.alloc(0),Buffer.from(text)])),e.final()]).toString('hex')+"'"};
const now=Math.floor(Date.now()/1000),chrome=t=>String(BigInt(t+11644473600)*1000000n),C=prof+'/.config/google-chrome/Default',F=prof+'/.mozilla/firefox/abc.default-release',login=pw(),old=pw();
fs.mkdirSync(C,{recursive:true});fs.writeFileSync(C+'/Bookmarks',JSON.stringify({roots:{bookmark_bar:{type:'folder',name:'bar',children:[{type:'url',name:'One',url:'https://one.example/'},{type:'folder',name:'Work',children:[{type:'url',name:'Two',url:'https://two.example/'},{type:'url',name:'Bad',url:'javascript:alert(1)'}]}]},other:{type:'folder',children:[]}}}));
sql(C+'/History',`create table urls(id integer primary key,url text,title text,visit_count int,last_visit_time int);insert into urls values(1,'https://seen.example/a','Seen',3,${chrome(now-60)}),(2,'chrome://settings/','x',1,${chrome(now)});`);
sql(C+'/Login Data',`create table logins(origin_url text,username_value text,password_value blob);insert into logins values('https://site.example/login','new',${seal('made-up-key','',login)}),('https://site.example/','old',${seal('peanuts','',old)});`);
const K='create table cookies(host_key text,top_frame_site_key text,name text,value text,encrypted_value blob,path text,expires_utc int,is_secure int,is_httponly int,samesite int);insert into cookies values',ck=(h,part,n,v,exp=now+86400)=>`('${h}','${part}','${n}','',${seal('made-up-key',h,v)},'/',${chrome(exp)},1,1,1)`;
sql(C+'/Network/Cookies',K+[ck('.site.example','','sid','good'),ck('host.example','','own','mine'),ck('.site.example','','gone','x',now-86400),ck('.embedded.example','https://outer.example','part','x')].join()+';');
const fc=(n,v,host,exp,attr='')=>`('${attr}','${n}','${v}','${host}','/',${exp},1,0,1)`;
sql(F+'/cookies.sqlite','pragma user_version=17;create table moz_cookies(originAttributes text,name text,value text,host text,path text,expiry int,isSecure int,isHttpOnly int,sameSite int);insert into moz_cookies values'+[fc('ms','ok','.fox.example',(now+86400)*1000),fc('sec','ok','.fox.example',now+86400),fc('msgone','x','.fox.example',(now-86400)*1000),fc('box','x','.fox.example',(now+86400)*1000,'^userContextId=2')].join()+';');
sql(F+'/places.sqlite',`create table moz_places(id integer primary key,url text,title text,last_visit_date int);create table moz_bookmarks(id integer primary key,fk int);insert into moz_places values(1,'https://fox.example/','Fox',${now}000000),(2,'https://two.example/','Two again',null);insert into moz_bookmarks values(1,1),(2,2);`);
let c,port,uiT;const start=async(...urls)=>{fs.rmSync(prof+'/DevToolsActivePort',{force:true});c=spawn(bin,[...(globalThis.X??[]),'--ozone-platform='+(process.env.PLAT??'x11'),'--password-store=basic','--user-data-dir='+prof,'--remote-debugging-port=0',...urls],{detached:true,stdio:'ignore',env:{...process.env,HOME:prof}});c.done=new Promise(r=>c.on('exit',(a,b)=>r(b??a)));for(let i=0;i<60&&!port;i++){await s(150);port=(()=>{try{return fs.readFileSync(prof+'/DevToolsActivePort','utf8').split('\n')[0]}catch{}})()}await s(1500)};
const list=async()=>(await(await fetch(`http://127.0.0.1:${port}/json`)).json());
const ev=async(t,x)=>{const w=new WebSocket(t.webSocketDebuggerUrl);await new Promise((r,j)=>{w.onopen=r;w.onerror=j});return new Promise(r=>{w.onmessage=e=>{const m=JSON.parse(e.data);if(m.id!==1)return;r(m.result?.result?.value);w.close()};w.send(JSON.stringify({id:1,method:'Runtime.evaluate',params:{expression:x,returnByValue:true,awaitPromise:true,userGesture:true}}));setTimeout(()=>r(null),4000)})};
const cmd=async o=>{uiT??=(await list()).find(t=>/^browsella:\/\/chrome\/$/.test(t.url));const r=await ev(uiT,`new Promise(r=>cefQuery({request:${JSON.stringify(JSON.stringify(o))},onSuccess:v=>r('ok'+v),onFailure:(c,e)=>r('no '+e)}))`);return r?.startsWith('ok')?JSON.parse(r.slice(2)||'{}'):{error:r}};
const st=()=>cmd({type:'state'});
const until=async f=>{for(let i=0;i<30;i++){const v=await f();if(v)return v;await s(120)}return null};
let bad=0;const T=async(n,f)=>{let ok=false,d='';try{ok=await until(f)}catch(e){d=String(e).slice(0,150)}if(!ok){bad++;}console.log(ok?'PASS':'FAIL',n,d)};
const done=async()=>{console.log(bad?bad+' failed':'all passed');try{process.kill(-c.pid,'SIGKILL')}catch{};await s(300);fs.rmSync(prof,{recursive:true,force:true,maxRetries:5});process.exit(bad?1:0)};
const lists=async()=>cmd({type:'lists'}),known=async u=>(await cmd({type:'revealPassword',origin:'https://site.example',username:u})).revealed?.password;
const cookies=async()=>{const v=await(await fetch(`http://127.0.0.1:${port}/json/version`)).json(),w=new WebSocket(v.webSocketDebuggerUrl);await new Promise(r=>w.onopen=r);return new Promise(r=>{w.onmessage=e=>{r(JSON.parse(e.data).result?.cookies??[]);w.close()};w.send(JSON.stringify({id:1,method:'Storage.getCookies'}))})};
await start();await skipSetup(port);uiT=null;await s(400);const src=(await lists()).importSources.map(x=>x.id);await T('both browsers found: '+src,()=>src.length===2);
let slow=0;const t0=Date.now();const run=cmd({type:'importFromBrowser',source:'google-chrome:Default',cookies:true,passwords:true});await s(300);
for(let k=0;k<8;k++){const t=Date.now();await st();slow=Math.max(slow,Date.now()-t);await s(100)}await run;
await T('usable while the keyring asks (longest wait '+slow+' ms)',()=>slow<700);
for(let k=0;k<60&&!/^Imported/.test((await st()).importResult??'');k++)await s(200);const said=(await st()).importResult;await T('says: '+said,()=>/2 bookmarks, 1 history entry, 2 cookies and 2 passwords/.test(said));
await T('bookmarks, no script address',async()=>(await lists()).bookmarks.map(b=>b.title).join()==='One,Two');await T('passwords, both key kinds',async()=>(await known('new'))===login&&(await known('old'))===old);
let jar=await cookies();const has=n=>jar.find(c=>c.name===n);await T('cookies with their value and flags',()=>has('sid')?.value==='good'&&has('sid').domain==='.site.example'&&has('sid').httpOnly&&has('own')?.domain==='host.example');await T('no expired cookie, none tied to another site',()=>!has('gone')&&!has('part'));
await cmd({type:'importFromBrowser',source:'firefox:abc.default-release',cookies:true,passwords:false});await until(async()=>/Firefox/.test((await st()).importResult));jar=await cookies();console.log('    ',(await st()).importResult);
await T('Firefox cookies, seconds and milliseconds',()=>['ms','sec'].every(n=>Math.abs((has(n)?.expires??0)-now-86400)<5));await T('no expired one, none from a container',()=>!has('msgone')&&!has('box'));await T('bookmark not doubled',async()=>(await lists()).bookmarks.length===3);
// The interface shows "Importing…" until the text changes: it must go away first, even when the same comes again.
await cmd({type:'importFromBrowser',source:'firefox:abc.default-release',cookies:false,passwords:false});await until(async()=>(await st()).importResult);const twice=[];for(let k=0;k<2;k++){const r=await cmd({type:'importFromBrowser',source:'firefox:abc.default-release',cookies:false,passwords:false});twice.push(r.importResult===null);await until(async()=>(await st()).importResult)}await T('the same import again ends too',()=>twice.every(Boolean));
const left=fs.readdirSync(tmpdir()).filter(n=>/^browsella-import/.test(n));await T('no copies left behind: '+left,()=>!left.length);
await done();
