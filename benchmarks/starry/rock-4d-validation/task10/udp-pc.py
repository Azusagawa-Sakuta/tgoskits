"""Run after R4_UDP_READY on the directly connected ROCK 4D."""
import time,sys
import socket,struct
pc,board='169.254.63.129','169.254.63.130'
count=256
def packet(seq,direction):
    return struct.pack('!I',seq)+bytes((j*13+seq*7+direction)&255 for j in range(4,1024))
with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as s:
    s.bind((pc,46378))
    s.connect((board,46379))
    s.settimeout(3.5)
    tx=bad=dup=0
    seen=set()
    for i in range(count):
        tx+=s.send(packet(i,17))==1024
        time.sleep(.003)
    for k in range(count*2):
        try: buf=s.recv(4096)
        except socket.timeout: break
        if len(buf)!=1024:
            bad+=1
            continue
        seq,=struct.unpack('!I',buf[:4])
        if seq>=count or buf!=packet(seq,73):bad+=1
        elif seq in seen:dup+=1
        else:seen.add(seq)
        if len(seen)==count:break
    print('PC rx=%d tx=%d missing=%d dup=%d bad=%d'%(len(seen),tx,count-len(seen),dup,bad))
    if len(seen)!=count or tx!=count or dup or bad: sys.exit(1)
