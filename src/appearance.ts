import type {CSSProperties} from 'react';

export type Accent={version:1;mode:'default'|'solid'|'gradient';colors:[string,string];angle:number};
export const defaultAccent:Accent={version:1,mode:'default',colors:['#175dce','#8bb2ff'],angle:90};
export function parseColor(value:string):string|null{
  const s=value.trim();
  if(/^#[\da-f]{6}$/i.test(s))return s.toLowerCase();
  if(/^#[\da-f]{3}$/i.test(s))return '#'+[...s.slice(1)].map(c=>c+c).join('').toLowerCase();
  const m=s.match(/^(?:rgb\(\s*)?(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})\s*\)?$/i);
  if(!m||/^rgb\(/i.test(s)!==s.endsWith(')'))return null;
  const channels=m.slice(1).map(Number);
  return channels.every(n=>n<=255)?'#'+channels.map(n=>n.toString(16).padStart(2,'0')).join(''):null;
}
export function readAccent(value:string|null|undefined):Accent{
  try{const a=JSON.parse(value||'null');if(a?.version===1&&['default','solid','gradient'].includes(a.mode)&&Array.isArray(a.colors)&&a.colors.length===2&&a.colors.every((c:unknown)=>typeof c==='string'&&/^#[\da-f]{6}$/i.test(c))&&Number.isInteger(a.angle)&&a.angle>=0&&a.angle<=360)return a;}catch{/* Older catalogs have no accent. */}
  return defaultAccent;
}
const rgb=(hex:string)=>[1,3,5].map(i=>parseInt(hex.slice(i,i+2),16));
const mix=(a:number[],b:number[],t:number)=>a.map((v,i)=>v+(b[i]-v)*t);
const hex=(a:number[])=>'#'+a.map(v=>Math.round(v).toString(16).padStart(2,'0')).join('');
export const luminance=(a:number[])=>a.map(v=>v/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4).reduce((s,v,i)=>s+v*[.2126,.7152,.0722][i],0);
export const contrast=(a:number[],b:number[])=>{const x=luminance(a),y=luminance(b);return(Math.max(x,y)+.05)/(Math.min(x,y)+.05);};
// Relative luminance is convex along an sRGB segment: its maximum is at an
// endpoint; ternary search also checks the interior minimum (e.g. red → green).
export function gradientRange(a:string,b:string){
  const x=rgb(a),y=rgb(b);let lo=0,hi=1;
  for(let i=0;i<64;i++){const l=(2*lo+hi)/3,r=(lo+2*hi)/3;if(luminance(mix(x,y,l))<luminance(mix(x,y,r)))hi=r;else lo=l;}
  return {min:Math.min(luminance(x),luminance(y),luminance(mix(x,y,(lo+hi)/2))),max:Math.max(luminance(x),luminance(y))};
}
export function accentTokens(accent:Accent,theme:'light'|'dark'):CSSProperties{
  const dark=theme==='dark',standard=accent.mode==='default';
  const first=standard?(dark?'#8bb2ff':'#175dce'):accent.colors[0];
  const second=accent.mode==='gradient'?accent.colors[1]:first;
  const base=rgb(first),surface=rgb(dark?'#21252b':'#ffffff'),bg=rgb(dark?'#17191d':'#f7f7f5');
  const selected=standard?(dark?'#243c61':'#dce8fa'):hex(mix(surface,mix(base,rgb(second),.5),.13));
  const tint=mix(base,rgb(second),.5);
  const sidebar=rgb(dark?'#1b1e23':'#f4f4f3');
  const navigationTint=mix(surface,tint,.16);
  const navigationFill=standard?(dark?'#2b466e':'#e2edff'):hex(
    [surface,bg,sidebar].some(color=>contrast(navigationTint,color)<1.12)
      ?mix(navigationTint,rgb(dark?'#f1f3f5':'#17191f'),.16)
      :navigationTint
  );
  let ink=base;
  for(let i=0;i<=100;i++){ink=mix(base,dark?[255,255,255]:[0,0,0],i/100);if([surface,bg,rgb(selected)].every(s=>contrast(ink,s)>=4.7))break;}
  const range=gradientRange(first,second);
  const black=(range.min+.05)/.05,white=1.05/(range.max+.05);
  const plate=black<4.6&&white<4.6;
  let navigationInk=ink;
  for(let i=0;i<=100&&contrast(rgb(hex(navigationInk)),rgb(navigationFill))<4.7;i++){
    navigationInk=mix(ink,dark?[255,255,255]:[0,0,0],i/100);
  }
  const videoRail = '#5f6a79';
  const railColor = rgb(videoRail);
  const videoAccent = luminance(base) > luminance(railColor) && contrast(base, railColor) >= 3
    ? first
    : '#96c4ff';
  return {'--accent':standard?(dark?'#8bb2ff':'#175dce'):hex(ink),'--accent-fill':accent.mode==='gradient'?`linear-gradient(${accent.angle}deg in srgb, ${first}, ${second})`:first,'--on-accent':plate||black>=4.6?'#000000':'#ffffff','--accent-plate':plate?'#ffffff':'transparent','--selected-bg':selected,'--selected-text':standard?(dark?'#c3d8ff':'#0649b8'):hex(ink),'--focus':hex(ink),'--navigation-fill':navigationFill,'--navigation-ink':standard?(dark?'#d8e9ff':'#123b82'):hex(navigationInk),'--video-rail':videoRail,'--video-accent':videoAccent} as CSSProperties;
}
