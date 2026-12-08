import {useEffect,useRef} from 'react';
import type {ReactNode} from 'react';
import {X} from 'lucide-react';
export default function Dialog({title,onClose,children,className=''}:{title:string;onClose:()=>void;children:ReactNode;className?:string}){
  const ref=useRef<HTMLDialogElement>(null);
  const closeRef=useRef(onClose);closeRef.current=onClose;
  useEffect(()=>{const dialog=ref.current;const trigger=document.activeElement;dialog?.showModal();return()=>{dialog?.close();if(trigger instanceof HTMLElement&&trigger.isConnected)trigger.focus();};},[]);
  return <dialog ref={ref} className={className} aria-label={title} onKeyDown={event=>{
    if(event.key!=='Tab')return;
    const controls=[...event.currentTarget.querySelectorAll<HTMLElement>('button:not(:disabled),input:not(:disabled),select:not(:disabled),textarea:not(:disabled),[tabindex="0"]')].filter(node=>node.getClientRects().length>0);
    const first=controls[0],last=controls.at(-1);
    if(!controls.includes(document.activeElement as HTMLElement)){event.preventDefault();(event.shiftKey?last:first)?.focus();}
    else if(event.shiftKey&&document.activeElement===first){event.preventDefault();last?.focus();}
    else if(!event.shiftKey&&document.activeElement===last){event.preventDefault();first?.focus();}
  }} onCancel={event=>{event.preventDefault();closeRef.current();}}><div className="dialog-heading"><h2>{title}</h2><button type="button" className="icon-button" aria-label="Закрыть" onClick={onClose}><X size={20}/></button></div>{children}</dialog>;
}
