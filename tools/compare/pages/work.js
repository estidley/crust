importScripts("part.js");
let count=0;
onmessage=(e)=>{const d=e.data;count++;
 if(d==="types")postMessage([typeof window,typeof document,typeof self,self===globalThis,typeof importScripts,self instanceof WorkerGlobalScope,typeof fetch,typeof localStorage]);
 else if(d==="part")postMessage(fromPart(4));
 else if(d==="throw")throw new Error("oops");
 else if(d==="fetch")fetch("part.js").then(r=>r.text()).then(t=>postMessage(t.length>10));
 else if(d==="timer")setTimeout(()=>postMessage("later"),20);
 else if(d==="busy"){const t=Date.now();while(Date.now()-t<300);postMessage("done")}
 else if(d==="name")postMessage([self.name,count>0,location.pathname]);
 else if(d==="close"){postMessage("bye");close()}
 else postMessage(d)};
