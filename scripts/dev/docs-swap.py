"""Put a new version's outputs into the pages whose blocks docs-rerecord.py can't take.

    python3 -X utf8 scripts/dev/docs-swap.py DIR      # from the repository's root

DIR holds `lab/` (docs-lab.sh's OUT) and `v06.log` (demo-v06.sh's output, BUILD=1). A line of a
recorded block is replaced by the recording's next line that reads the same once numbers, ids and
the program's path are masked, so only those change. A line that still names an old version after
it is drift: copy it by hand. Numbers quoted in prose (upgrade.md's longest wait) are by hand too.
"""
import re
import sys

R=sys.argv[1]
rd=lambda f:open(f,encoding='utf-8').read().split('\n')
def mask(l):
    l=re.sub(r'/home/todd/bin/ductus|…/ductus','DUCTUS',l)
    l=re.sub(r'\b[0-9a-f]{11,}(-[0-9a-f]+)?\b','X',l)
    return re.sub(r'\d+(\.\d+)*','#',l).rstrip()
v06=[re.sub(r'^     \| |^   (?=\$ )','',l) for l in rd(R+'/v06.log')]
lab=lambda *n:[l for x in n for l in rd(f'{R}/lab/{x}.txt')]
P={'docs/upgrade.md':lab('check','check-fail','check-json','replay-baseline','handover'),'docs/operate/cli.md':lab('audit'),
'docs/operate/deployments.md':lab('handover-warn'),'docs/operate/resend.md':lab('replay'),'docs/troubleshooting.md':lab('owner'),
'docs/operate/releases.md':lab('manifest'),'docs/first-interface.md':[]}
for p,pool in P.items():
    raw=open(p,encoding='utf-8',newline='').read(); crlf='\r\n' in raw; L=raw.replace('\r\n','\n').split('\n')
    at={'lab':0,'v06':0}; inb=False; n=0; miss=[]
    for i,l in enumerate(L):
        if l.startswith('```'):
            if inb: inb=False
            else:
                inb=True; src='v06' if i and 'scripts/demo-v06.sh' in L[i-1] else 'lab'
                use= src=='v06' or p!='docs/operate/releases.md' or (l=='```json' and L[i+2].startswith('  "format"'))
            continue
        if not inb or not use or not re.search(r'\d',l): continue
        S=v06 if src=='v06' else pool
        k=next((k for k in range(at[src],len(S)) if mask(S[k])==mask(l)),None)
        if k is None:
            if re.search(r'ductus.*\d+\.\d+\.\d+',l): miss.append((i+1,l[:130]))
            continue
        at[src]=k+1
        new=S[k].rstrip()
        if '…/ductus' in l: new=new.replace('/home/todd/bin/ductus','…/ductus')
        if new!=l: L[i]=new; n+=1
    open(p,'w',encoding='utf-8',newline='').write('\n'.join(L).replace('\n','\r\n') if crlf else '\n'.join(L))
    print(p,n,*miss,sep='\n   ')
