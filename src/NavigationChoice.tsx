import type {KeyboardEvent} from 'react';

export function navigateChoices(event:KeyboardEvent<HTMLDivElement>){
  if(event.altKey||event.ctrlKey||event.metaKey||event.shiftKey)return;
  const {key,currentTarget,target}=event;
  if(key!=='ArrowLeft'&&key!=='ArrowRight'&&key!=='Home'&&key!=='End')return;
  const choices=[...currentTarget.querySelectorAll<HTMLButtonElement>(':scope > button:is([role="tab"],[aria-pressed]):not(:disabled)')];
  const index=choices.indexOf(target as HTMLButtonElement);
  if(index<0)return;
  const last=choices.length-1;
  const next=key==='Home'?0:key==='End'?last:key==='ArrowRight'?(index+1)%choices.length:(index+last)%choices.length;
  event.preventDefault();
  choices[next].focus();
  if(next!==index)choices[next].click();
}

export function ChoiceLabel({children}:{children:string}){
  return <span className="choice-label">
    <span aria-hidden="true">{children}</span>
    <span>{children}</span>
  </span>;
}
