from collections import defaultdict
def load(f):
    d={};c=None
    for l in open(f,encoding='utf-8',errors='replace'):
        l=l.rstrip('\n')
        if l[:1]=='@': c=d[l[1:]]=set(); continue
        k,o,n=l.split(' ',2); c.add((k,int(o),n))
    return d
W=['tolerant','mago','phprs','ts']
base={w:load(f'facts/{w}.base') for w in W}
print('base sets identical:',{w:sum(base[w][i]==base['tolerant'][i] for i in base[w]) for w in W})
mut={w:load(f'facts/{w}.mut') for w in W}
man=[l.rstrip('\n').split('\t') for l in open('cases/manifest.tsv')]
want={'arrow':'$zzRecv','arrow_part':'$zzRecv','call_open':'$zzRecv','chain':'$zzRecv->foo()','static':'ZzRecv','if_arrow':'$zzRecv','nested':'$zzRecv','closure':'$zzRecv','eof':'$zzRecv'}
R=defaultdict(lambda:[0]*7)
for id,ed,pos,ln,p in man:
    pos,ln=int(pos),int(ln)
    for w in W:
        b=base[w][id]; got=mut[w][f'{id}__{ed}']
        exp={(k,o if o<pos else o+ln,n) for k,o,n in b if ed!='eof' or o<pos}
        decl={x for x in exp if x[0] in 'CMF'}; use=exp-decl
        for key in((ed,w),('ALL',w)):
            r=R[key]; r[0]+=1; r[1]+=len(decl); r[2]+=len(decl&got); r[3]+=len(use); r[4]+=len(use&got); r[5]+=(decl<=got)
            if ed in want: r[6]+=any(k=='R' and n==want[ed] for k,o,n in got)
eds=list(dict.fromkeys(m[1] for m in man))+['ALL']
for t,f in(('declarations kept %',lambda r:100*r[2]/r[1]),('files with every declaration kept %',lambda r:100*r[5]/r[0]),('uses kept %',lambda r:100*r[4]/max(r[3],1))):
    print('\n'+t); print(f"{'':12}"+''.join(f'{w:>10}' for w in W))
    for e in eds: print(f'{e:12}'+''.join(f'{f(R[e,w]):10.1f}' for w in W))
print('\nreceiver found %')
for e in want: print(f'{e:12}'+''.join(f'{100*R[e,w][6]/R[e,w][0]:10.1f}' for w in W))
