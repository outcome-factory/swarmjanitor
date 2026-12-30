import {readFileSync} from "node:fs";
import {execFileSync} from "node:child_process";
const d=process.env.HOME+"/.swarmjanitor/";
const rows=readFileSync(d+"status-folders.json","utf8").trim().split("\n").map(l=>JSON.parse(l));
const sizes=JSON.parse(readFileSync(d+"sizes.json","utf8"));
const left=rows.filter(r=>r[4]!=="clearable");const set=new Set(left.map(r=>r[0]));
const inside=p=>{for(let i=p.lastIndexOf("/");i>0;i=p.lastIndexOf("/",i-1))if(set.has(p.slice(0,i)))return true;return false};
const un=left.filter(r=>!inside(r[0])&&sizes[r[0]]===undefined);
console.log("unsized outer",un.length);
const out=[];
for(const r of un){let k=0;try{k=Number(execFileSync("/usr/bin/du",["-sk",r[0]],{stdio:["ignore","pipe","ignore"]}).toString().split("\t")[0])}catch(e){k=Number(e.stdout?.toString().split("\t")[0])||0}out.push([k*1024,r[0],r[1],r[4]])}
out.sort((a,b)=>b[0]-a[0]);
console.log("unsized total GB",(out.reduce((s,x)=>s+x[0],0)/1e9).toFixed(2));
for(const o of out.slice(0,8))console.log((o[0]/1e9).toFixed(1),o[2],o[3],o[1].replace(process.env.HOME,"~"));
