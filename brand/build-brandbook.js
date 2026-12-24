// node brand/build-brandbook.js → brand/VITRUM-brandbook.pdf
const {chromium}=require('playwright'),path=require('path');
(async()=>{const b=await chromium.launch(),p=await b.newPage({viewport:{width:1600,height:900}});await p.goto('file://'+path.join(__dirname,'brandbook.html'));await p.waitForTimeout(500);
await p.pdf({path:path.join(__dirname,'VITRUM-brandbook.pdf'),width:'1600px',height:'900px',printBackground:true});await b.close()})();
