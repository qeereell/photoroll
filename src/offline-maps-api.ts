import {invoke} from '@tauri-apps/api/core';
import type {MapBounds,PlaceQuery} from './places-api';

export const OFFLINE_MIN_ZOOM=8;
export const OFFLINE_MAX_ZOOM=14;
export const OFFLINE_EDGE=2**OFFLINE_MAX_ZOOM;
export interface OfflineArea {x:number;end_x:number;y:number;end_y:number}
export interface OfflineRegion {id:string;title:string;area:OfflineArea;bytes:number;count:number;min_zoom:number}
export interface OfflineLibrary {directory:string;regions:OfflineRegion[]}
export interface OfflineSuggestion {name:string;bounds:MapBounds;count:number;cell_x:number;cell_y:number}
export interface OfflineStatus {
  phase:''|'index'|'download'|'failed'|'cancelled'|'installed';
  done:number;total:number;message:string;region_id:string;
}

export const offlineMaps={
  library:()=>invoke<OfflineLibrary>('offline_regions'),
  suggestions:(query:PlaceQuery,automatic=false)=>invoke<OfflineSuggestion[]>('offline_suggestions',{query,automatic}),
  status:()=>invoke<OfflineStatus>('offline_status'),
  start:(bounds:MapBounds,title:string,automatic=false)=>invoke<OfflineStatus>('offline_start',{bounds,title,automatic}),
  cancel:()=>invoke<void>('offline_cancel'),
  remove:(id:string)=>invoke<void>('offline_remove',{id}),
  tile:(regionIds:string[],z:number,x:number,y:number)=>invoke<ArrayBuffer>('offline_tile',{regionIds,z,x,y}),
};

function mercatorY(y:number){
  return Math.atan(Math.sinh(Math.PI*(1-2*y/OFFLINE_EDGE)))*180/Math.PI;
}
export function installedBounds({x,end_x,y,end_y}:OfflineArea):MapBounds{
  return {west:x/OFFLINE_EDGE*360-180,east:end_x/OFFLINE_EDGE*360-180,
    north:mercatorY(y),south:mercatorY(end_y)};
}

export function tileCoverage(region:OfflineRegion,z:number,x:number,y:number){
  if(z<region.min_zoom)return [];
  const span=2**(OFFLINE_MAX_ZOOM-z);
  const west=x*span;
  const north=y*span;
  const {area}=region;
  const top=Math.max(area.y,north);
  const bottom=Math.min(area.end_y,north+span);
  if(top>=bottom)return [];
  return [area.x,area.x-OFFLINE_EDGE].flatMap((left,index)=>{
    const right=area.end_x-index*OFFLINE_EDGE;
    const start=Math.max(left,west);
    const end=Math.min(right,west+span);
    return start<end?[{left:(start-west)/span,top:(top-north)/span,width:(end-start)/span,height:(bottom-top)/span}]:[];
  });
}
