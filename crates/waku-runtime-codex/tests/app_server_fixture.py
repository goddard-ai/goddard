#!/usr/bin/env python3
import sys,json,os
with open('provider-starts.txt','a') as f: f.write(str(os.getpid())+'\n')
with open('provider-environment.json','w') as f: json.dump(sorted(k for k in os.environ if k.startswith('GODDARD_') or k=='WAKU_STABLE_RUNTIME_ROOT'),f)
thread='fixture-thread'
turn='native-turn'
compact_count=0
goal=None
def emit(v): print(json.dumps(v),flush=True)
def notice(m,p): emit({'method':m,'params':p})
def request(i,m): emit({'id':i,'method':m,'params':{'threadId':thread,'turnId':turn,'tool':'runtime_probe','arguments':{},'callId':'call'}})
for line in sys.stdin:
    v=json.loads(line)
    with open('received.jsonl','a') as f: f.write(json.dumps(v)+'\n')
    method=v.get('method')
    if method=='initialize': emit({'id':v['id'],'result':{}})
    elif method=='thread/start': emit({'id':v['id'],'result':{'thread':{'id':thread}}})
    elif method=='thread/goal/set':
        params=v['params']
        assert params.pop('threadId')==thread and set(params)<= {'objective','status'}
        if params.get('status')=='paused':
            assert 'objective' not in params
        if params.get('objective')=='replacement':
            assert goal is None
        goal={**(goal or {'status':'active','tokensUsed':17}),**params}
        emit({'id':v['id'],'result':{'goal':goal}})
    elif method=='thread/goal/get':
        assert v['params']=={'threadId':thread}
        goal['tokensUsed']=42
        emit({'id':v['id'],'result':{'goal':goal}})
        notice('thread/goal/cleared',{'threadId':'foreign'})
    elif method=='thread/goal/clear':
        assert v['params']=={'threadId':thread}
        goal=None
        emit({'id':v['id'],'result':{}})
    elif method=='thread/compact/start':
        assert v['params']=={'threadId':thread}
        compact_count+=1
        if compact_count==2:
            emit({'id':v['id'],'error':{'code':-32000,'message':'fixture refusal'}})
            continue
        emit({'id':v['id'],'result':{}})
        notice('turn/started',{'threadId':thread,'turn':{'id':'compact-turn','status':'inProgress'}})
        for stage in ('started','completed'):
            notice('item/'+stage,{'threadId':thread,'turnId':'compact-turn','item':{'type':'contextCompaction','id':'compact-item'}})
        notice('turn/completed',{'threadId':thread,'turn':{'id':'compact-turn','status':'completed'}})
    elif method=='turn/start':
        emit({'id':v['id'],'result':{'turn':{'id':turn}}})
        notice('turn/started',{'threadId':thread,'turn':{'id':turn,'status':'inProgress'}})
        notice('thread/settings/updated',{'threadId':thread,'threadSettings':{'model':v['params'].get('model','native-default'),'effort':v['params'].get('effort','medium')}})
        notice('item/agentMessage/delta',{'threadId':thread,'turnId':'foreign-turn','delta':'must-ignore-foreign'})
        text=v['params']['input'][0]['text']
        for context in ('goddard-boss-context', 'goddard-provider-context', 'boss-persona'):
            while text.startswith(f'<{context}>\n'):
                _, _, text = text.partition(f'\n</{context}>\n\n')
        if text=='oversize':
            print('x'*1048577,flush=True)
        elif text=='cancel':
            notice('item/agentMessage/delta',{'threadId':thread,'turnId':turn,'delta':'waiting'})
        elif text=='assistant-failure':
            notice('turn/completed',{'threadId':thread,'turn':{'id':turn,'status':'failed','error':{'message':'fixture failure'}}})
        elif text=='assistant-answer':
            notice('item/agentMessage/delta',{'threadId':thread,'turnId':turn,'delta':'assistant done'})
            notice('turn/completed',{'threadId':thread,'turn':{'id':turn,'status':'completed'}})
        elif text=='abandon':
            request(77,'item/tool/call')
            notice('serverRequest/resolved',{'threadId':thread,'requestId':77})
            request(78,'item/commandExecution/requestApproval')
            notice('item/agentMessage/delta',{'threadId':thread,'turnId':turn,'delta':'abandoned'})
            notice('turn/completed',{'threadId':thread,'turn':{'id':turn,'status':'completed'}})
        else:
            notice('item/agentMessage/delta',{'threadId':thread,'turnId':turn,'delta':'before'})
            request(11,'item/tool/call')
    elif method=='turn/steer':
        if v['params']['input'][0]['text']=='refuse-steer': emit({'id':v['id'],'error':{'code':-32000,'message':'refused'}})
        else: emit({'id':v['id'],'result':{}})
    elif method=='turn/interrupt':
        emit({'id':v['id'],'result':{}})
        notice('turn/completed',{'threadId':thread,'turn':{'id':turn,'status':'interrupted'}})
    elif method is None:
        i=v['id']
        notice('serverRequest/resolved',{'threadId':thread,'requestId':i})
        if i==11:
            notice('item/completed',{'threadId':thread,'turnId':turn,'item':{'type':'dynamicToolCall','id':'call','status':'completed','success':v['result']['success'],'contentItems':v['result']['contentItems']}})
        if i==11: request('11','item/commandExecution/requestApproval')
        elif i=='11': request('input','item/tool/requestUserInput')
        else:
            notice('item/agentMessage/delta',{'threadId':thread,'turnId':turn,'delta':'after'})
            notice('turn/completed',{'threadId':thread,'turn':{'id':turn,'status':'completed'}})
