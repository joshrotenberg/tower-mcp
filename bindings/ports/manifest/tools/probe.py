#!/usr/bin/env python3
"""Stdio MCP probe: initialize + list tools/resources/templates/prompts; raw responses to JSONL.
usage: probe.py <out.jsonl> <cwd> <timeout_s> -- <command> [args...]   (env from caller)"""
import sys,subprocess,json,os,threading,time,signal
out,cwd,tmo=sys.argv[1],sys.argv[2],float(sys.argv[3]); cmd=sys.argv[5:]
PV=os.environ.pop('PROBE_PROTOCOL','2025-06-18')
p=subprocess.Popen(cmd,cwd=cwd,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=open(out+'.stderr','wb'),start_new_session=True)
lines=[];done=threading.Event()
def rd():
    for l in p.stdout:
        lines.append(l)
    done.set()
threading.Thread(target=rd,daemon=True).start()
def send(o): 
    try: p.stdin.write((json.dumps(o)+'\n').encode()); p.stdin.flush()
    except Exception as e: pass
def wait(i,t):
    end=time.time()+t
    while time.time()<end:
        for l in list(lines):
            try:
                if json.loads(l).get('id')==i and 'method' not in json.loads(l): return True
            except Exception: pass
        if done.is_set(): return False
        time.sleep(0.05)
    return False
t0=time.time()
send({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":PV,"capabilities":{},"clientInfo":{"name":"probe","version":"0"}}})
ok=wait(1,tmo); t1=time.time()
if ok:
    send({"jsonrpc":"2.0","method":"notifications/initialized"})
    for i,m in [(2,"tools/list"),(3,"resources/list"),(4,"resources/templates/list"),(5,"prompts/list")]:
        send({"jsonrpc":"2.0","id":i,"method":m,"params":{}}); wait(i,20)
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
# summary
r={}
for l in lines:
    try: j=json.loads(l)
    except Exception: continue
    if 'id' in j and 'method' not in j: r[j['id']]=j
def n(i,k): 
    x=r.get(i,{})
    return len(x['result'].get(k,[])) if 'result' in x else ('ERR' if 'error' in x else None)
tools=[t['name'] for t in r.get(2,{}).get('result',{}).get('tools',[])]
si=r.get(1,{}).get('result',{})
print(json.dumps(dict(init=ok,init_s=round(t1-t0,2),proto=si.get('protocolVersion'),server=si.get('serverInfo'),ntools=len(tools),tools=tools,resources=n(3,'resources'),templates=n(4,'resourceTemplates'),prompts=n(5,'prompts'))))
