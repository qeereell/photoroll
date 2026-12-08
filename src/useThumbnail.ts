import {useEffect,useState} from 'react';
import {api,readableError} from './api';
import type {Photo,Preview} from './api';

// Retain only a small working set of decoded URLs; originals are never put here.
const previews=new Map<string,Preview>();

type ThumbnailJob={cancelled:boolean;run:()=>Promise<void>};
const thumbnailJobs:ThumbnailJob[]=[];
let runningThumbnails=0;
function drainThumbnails(){
  while(runningThumbnails<2&&thumbnailJobs.length){
    const job=thumbnailJobs.shift()!;if(job.cancelled)continue;
    runningThumbnails++;
    void job.run().finally(()=>{runningThumbnails--;drainThumbnails();});
  }
}

export function useThumbnail(photo:Pick<Photo,'id'|'content_revision'>) {
  const key=`${photo.id}:${photo.content_revision}`;
  const [result,setResult]=useState<Preview|null>(()=>previews.get(key)||null);
  const [failure,setFailure]=useState('');
  const [retry,setRetry]=useState(0);
  useEffect(()=> {
    let active=true;
    const cached=previews.get(key);
    if(cached){setResult(cached);return;}
    setResult(null);setFailure('');
    const job:ThumbnailJob={cancelled:false,run:async()=>{
      try{
        const value=await api.preview(photo.id,512);
        previews.set(key,value);
        if(previews.size>400)previews.delete(previews.keys().next().value!);
        if(active)setResult(value);
      }catch(error){if(active)setFailure(readableError(error));}
    }};
    thumbnailJobs.push(job);drainThumbnails();
    return()=>{active=false;job.cancelled=true;};
  },[key,photo.id,retry]);
  return {result,failure,retry:()=>setRetry(n=>n+1)};
}
