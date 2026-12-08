import {invoke} from '@tauri-apps/api/core';
import type {PhotoPage,Query} from './api';

export interface MapBounds {south:number;west:number;north:number;east:number}
export type PlaceQuery=Omit<Query,'offset'|'limit'>;
export interface MapView {bounds:MapBounds;columns:number;rows:number;zoom:number}
export const STREET_TILES_MIN_ZOOM=6;
export interface MapMarker {
  id:number;
  revision:number;
  latitude:number;
  longitude:number;
  count:number;
  bounds:MapBounds;
}
export interface City {name:string;country:string;latitude:number;longitude:number}
export interface ViewportResult {markers:MapMarker[];page:PhotoPage}

export const placesApi={
  viewport:(query:PlaceQuery,view:MapView,limit:number)=>invoke<ViewportResult>('places_viewport',{
    query:{...query,bounds:view.bounds,limit},columns:view.columns,rows:view.rows,
  }),
  extent:(query:PlaceQuery)=>invoke<MapBounds|null>('places_extent',{query}),
  search:(text:string)=>invoke<City[]>('places_search',{text}),
  tile:(z:number,x:number,y:number)=>invoke<ArrayBuffer>('places_tile',{z,x,y}),
  clearTiles:()=>invoke<void>('places_clear_tiles'),
  attribution:()=>invoke<void>('places_open_external',{site:'osm'}),
  external:(latitude:number,longitude:number)=>invoke<void>('places_open_external',{site:'yandex',latitude,longitude}),
};
