import {invoke} from '@tauri-apps/api/core';
export interface VideoDetails {duration_ms:number|null;width:number|null;height:number|null;frame_rate:number|null;taken_at:string|null;camera:string|null;location:string|null;issue:string|null;poster_issue:string|null}
export interface Video {id:number;path:string;size_bytes:number;modified_ns:string;content_revision:number;favorite:boolean;metadata_state:string;details:VideoDetails|null}
export interface VideoQuery {search:string;root_id:number|null;duration:string;size:string;oldest_first:boolean;favorite_only:boolean}
export interface VideoDay {day:string|null;count:number}
export interface NativePlayback {
  ready:boolean;
  playing:boolean;
  position:number;
  duration:number;
  error:string|null;
}
export type NativeControl = {type:'toggle'} | {type:'seek'|'volume';value:number};
export interface NativeBounds {x:number;y:number;width:number;height:number}
export const videoApi={
  list:(query:VideoQuery,offset=0)=>invoke<{total:number;items:Video[];groups:VideoDay[]}>('video_list',{query:{...query,offset,limit:100}}),
  count:()=>invoke<number>('video_count'),
  preview:(id:number)=>invoke<{poster:string|null;details:VideoDetails}>('video_preview',{id}),
  source:(id:number)=>invoke<string>('video_source',{id}),
  startNative:(id:number,key:string,volume:number,bounds:NativeBounds|null)=>invoke<void>('video_native_start',{id,key,volume,bounds}),
  nativeStatus:(key:string)=>invoke<NativePlayback>('video_native_status',{key}),
  nativeBounds:(key:string,bounds:NativeBounds|null)=>invoke<void>('video_native_bounds',{key,bounds}),
  controlNative:(key:string,control:NativeControl)=>invoke<void>('video_native_control',{key,control}),
  stopNative:(key:string)=>invoke<void>('video_native_stop',{key}),
  fallback:(id:number,startSeconds=0)=>invoke<string>('video_fallback_source',{id,startSeconds}),
  cancelFallback:(id:number)=>invoke<void>('video_cancel_fallback',{id}),
  action:(id:number,action:'favorite'|'open'|'reveal',value:boolean|null=null)=>invoke<void>('video_action',{id,action,value}),
};
export function durationLabel(ms:number|null|undefined){if(ms==null)return 'Длительность неизвестна';const seconds=Math.floor(ms/1000);return seconds>=3600?`${Math.floor(seconds/3600)}:${String(Math.floor(seconds/60)%60).padStart(2,'0')}:${String(seconds%60).padStart(2,'0')}`:`${Math.floor(seconds/60)}:${String(seconds%60).padStart(2,'0')}`;}
