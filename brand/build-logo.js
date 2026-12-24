// Собирает все файлы знака VITRUM из одной геометрии.
// node brand/build-logo.js  → brand/logo/*.svg|png, app-icon.png, src-tauri/icons/src/*.png
const fs=require('fs'),path=require('path');
const C={vaida:'#275A8C',cream:'#F4F1EA',glacies:'#B4D3EC',glass:'#4C7CAB',ink:'#0E1318'};
const GLASS='M18 38H82L64.5 78.5Q61.7 85 54.6 85H45.4Q38.3 85 35.5 78.5Z';
const GLASS_S='M12 36H88L65 81Q61.7 88 54.6 88H45.4Q38.3 88 35 81Z';
const wave=(y,a,x0=18,x1=82)=>{const w=(x1-x0)/2,r=v=>+v.toFixed(2);return `M${x0} ${y}C${r(x0+w*.36)} ${y-a} ${r(x0+w*.64)} ${y-a} ${x0+w} ${y}S${r(x1-w*.36)} ${y+a} ${x1} ${y}V100H${x0}Z`};
// large — от 48 px; small — 16…32 px: толще ободок, стакан почти полный: на мелком размере важнее силуэт V
function mark(c,{small=false}={}){return `<clipPath id="g"><path d="${small?GLASS_S:GLASS}"/></clipPath><g clip-path="url(#g)">${!small?`<path fill="${c.glass}" d="M0 37H100V100H0Z"/>`:''}<path fill="${c.liquid}" d="${small?wave(45,7,8,92):wave(55,11)}"/></g><rect fill="${c.rim}" x="${small?12:14}" y="${small?12:17}" width="${small?76:72}" height="${small?16:14}" rx="${small?8:7}"/>`}
const svg=(b,vb='0 0 100 100')=>`<svg xmlns="http://www.w3.org/2000/svg" viewBox="${vb}">${b}</svg>\n`;
const tile=(bg,c,o={})=>svg((o.small?`<rect width="100" height="100" rx="20" fill="${bg}"/>`:`<rect x="3" y="3" width="94" height="94" rx="20" fill="${bg}"/>`)+mark(c,o));
const main={rim:C.cream,liquid:C.glacies,glass:C.glass};
const out={
 'icon.svg':tile(C.vaida,main),
 'icon-small.svg':tile(C.vaida,main,{small:true}),
 'mark-on-dark.svg':svg(mark({rim:C.cream,liquid:C.glacies,glass:'#2B3B4B'}),'10 12 80 78'),
 'mark-on-vaida.svg':svg(mark(main),'10 12 80 78'),
 'mark-on-light.svg':svg(mark({rim:C.ink,liquid:C.vaida,glass:'#C9DBEA'}),'10 12 80 78'),
 'mark-mono-white.svg':svg(mark({rim:'#fff',liquid:'#fff',glass:'rgba(255,255,255,.38)'}),'10 12 80 78'),
 'mark-mono-black.svg':svg(mark({rim:'#000',liquid:'#000',glass:'rgba(0,0,0,.3)'}),'10 12 80 78'),
};
const L=path.join(__dirname,'logo'),root=path.join(__dirname,'..'),tmp=process.argv[2]||L;
for(const f in out)fs.writeFileSync(path.join(L,f),out[f]);
(async()=>{const {chromium}=require('playwright');const b=await chromium.launch();
 const png=async(f,s,to)=>{const p=await b.newPage({viewport:{width:s,height:s}});await p.setContent(`<body style="margin:0"><img style="display:block;width:${s}px;height:${s}px" src="data:image/svg+xml,${encodeURIComponent(out[f])}">`);await p.waitForTimeout(60);await p.screenshot({path:to,omitBackground:true});await p.close()};
 await png('icon.svg',1024,path.join(root,'app-icon.png'));await png('icon.svg',512,path.join(L,'icon-512.png'));
 for(const s of [16,20,24,32,40,48,64,128,256])await png(s<=40?'icon-small.svg':'icon.svg',s,path.join(tmp,`ico-${s}.png`));
 await b.close()})();
