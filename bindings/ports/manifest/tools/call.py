#!/usr/bin/env python3
"""usage: call.py <out.jsonl> <cwd> <timeout_s> <calls.json> -- <command> [args...]
calls.json: [[tool, {args}], ...]. Raw responses to out; prints truncated results."""
import sys,subprocess,json,os,threading,time,signal
out,cwd,tmo,calls=sys.argv[1],sys.argv[2],float(sys.argv[3]),json.loads(sys.argv[4]); cmd=sys.argv[6:]
p=subprocess.Popen(cmd,cwd=cwd,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=open(out+'.stderr','wb'),start_new_session=True)
lines=[];done=threading.Event()
def rd():
    for l in p.stdout: lines.append(l)
    done.set()
threading.Thread(target=rd,daemon=True).start()
def send(o):
    try: p.stdin.write((json.dumps(o)+'\n').encode()); p.stdin.flush()
    except Exception: pass
def wait(i,t):
    end=time.time()+t
    while time.time()<end:
        for l in list(lines):
            try:
                j=json.loads(l)
                if j.get('id')==i and 'method' not in j: return j
            except Exception: pass
        if done.is_set(): return None
        time.sleep(0.05)
    return None
send({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"probe","version":"0"}}})
ok=wait(1,30)
res=[]
if ok:
    send({"jsonrpc":"2.0","method":"notifications/initialized"})
    for k,(tool,args) in enumerate(calls):
        i=10+k
        send({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":tool,"arguments":args}})
        j=wait(i,tmo)
        if j is None: res.append((tool,'TIMEOUT/EXIT'))
        elif 'error' in j: res.append((tool,'RPCERR '+json.dumps(j['error'])[:200]))
        else:
            r=j['result']; txt=' '.join(c.get('text','<'+c.get('type','?')+'>') for c in r.get('content',[]))
            res.append((tool,('ISERROR ' if r.get('isError') else 'OK ')+txt[:220].replace('\n',' ')))
try: p.stdin.close()
except Exception: pass
time.sleep(0.3)
try: os.killpg(p.pid,signal.SIGTERM)
except Exception: pass
try: p.wait(5)
except Exception:
    try: os.killpg(p.pid,signal.SIGKILL)
    except Exception: pass
with open(out,'wb') as f:
    for l in lines: f.write(l if l.endswith(b'\n') else l+b'\n')
print(json.dumps(dict(init=bool(ok),results=res)))
