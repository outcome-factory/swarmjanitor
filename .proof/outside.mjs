import {readFileSync} from "node:fs";
import {execFileSync} from "node:child_process";
const d=process.env.HOME+"/.swarmjanitor/";
const rows=readFileSync(d+"status-folders.json","utf8").trim().split("\n").map(l=>JSON.parse(l));
const left=rows.filter(r=>r[4]!=="clearable");
const set=new Set(left.map(r=>r[0]));
const inside=p=>{for(let i=p.lastIndexOf("/");i>0;i=p.lastIndexOf("/",i-1))if(set.has(p.slice(0,i)))return true;return false};
const outer=left.filter(r=>!inside(r[0]));
const sizes=JSON.parse(readFileSync(d+"sizes.json","utf8"));
let sum=0,n=0,gone=0,nodeSum=0,nodeN=0;const states={};
for(const r of outer){
  let k;try{k=Number(execFileSync("/usr/bin/du",["-sk",r[0]],{stdio:["ignore","pipe","ignore"]}).toString().split("\t")[0]);}catch(e){const o=e.stdout?.toString().split("\t")[0];k=o?Number(o):null}
  if(k==null||Number.isNaN(k)){gone++;continue}
  sum+=k*1024;n++;states[r[4]]=(states[r[4]]||0)+k*1024;
  if(sizes[r[0]]!==undefined){nodeSum+=sizes[r[0]];nodeN++}
}
console.log(JSON.stringify({left:left.length,outer:outer.length,measured:n,gone,outsideGb:+(sum/1e9).toFixed(2),nodeSizedGbSameFolders:+(nodeSum/1e9).toFixed(2),nodeSizedN:nodeN,byState:Object.fromEntries(Object.entries(states).map(([k,v])=>[k,+(v/1e9).toFixed(2)]))}));
