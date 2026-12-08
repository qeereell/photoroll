import {useEffect,useState} from 'react';
import {UserRound} from 'lucide-react';
import {api,assetUrl} from './api';

const urls=new Map<number,string>();
let cacheGeneration=0;
export function resetFaceImages(){cacheGeneration++;urls.clear();}
type Job={cancelled:boolean;run:()=>Promise<void>};const jobs:Job[]=[];let running=0;
function drain(){while(running<2&&jobs.length){const job=jobs.shift()!;if(job.cancelled)continue;running++;void job.run().finally(()=>{running--;drain();});}}
export default function FaceImage({faceId,file}:{faceId:number|null;file?:string|null}){
  const [src,setSrc]=useState(file|| (faceId?urls.get(faceId):'')||'');const [failed,setFailed]=useState(false);
  useEffect(()=>{setFailed(false);setSrc(file||(faceId?urls.get(faceId):'')||'');if(file||!faceId||urls.has(faceId))return;let active=true;const generation=cacheGeneration;const job:Job={cancelled:false,run:async()=>{try{const value=await api.faceImage(faceId);if(generation!==cacheGeneration)return;urls.set(faceId,value);if(urls.size>160)urls.delete(urls.keys().next().value!);if(active)setSrc(value);}catch{if(active)setFailed(true);}}};jobs.push(job);drain();return()=>{active=false;job.cancelled=true;};},[faceId,file]);
  return src&&!failed?<img src={assetUrl(src)} width="256" height="256" alt="" onError={()=>setFailed(true)}/>:<span className="face-placeholder" aria-hidden="true" title={failed?'Портрет недоступен':'Портрет не выбран'}><UserRound size={36}/></span>;
}
