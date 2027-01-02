"""Start the cassette stub (stub.py), make it the HTTPS proxy of the server given on the command
line, then become that server. Used the same way for the original and for the port.

The stub answers TLS for the AWS hosts itself, so it needs a certificate the server trusts: a
throwaway CA and a leaf for the three host names are made with `openssl` in the run's private
TMPDIR, and SSL_CERT_FILE (which httpx reads) names that CA only. No key is kept or committed.
"""

import os
import subprocess
import sys

here = os.path.dirname(os.path.abspath(__file__))
tmp = os.path.join(os.environ.get("TMPDIR") or "/tmp", "docs-cassette-%d" % os.getpid())
os.makedirs(tmp)
ca_key, ca, key, csr, cert, ext = (os.path.join(tmp, n) for n in ("ca.key", "ca.pem", "leaf.key", "leaf.csr", "leaf.pem", "leaf.ext"))
hosts = ("docs.aws.amazon.com", "proxy.search.docs.aws.com", "api.contentrecs.docs.aws.com")
with open(ext, "w") as fh:
    fh.write("basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n"
             "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid\nsubjectAltName=" + ",".join("DNS:" + h for h in hosts) + "\n")
ec = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"]
quiet = {"stdin": subprocess.DEVNULL, "stdout": subprocess.DEVNULL, "stderr": subprocess.PIPE, "check": True}
subprocess.run(["openssl", "req", "-x509", *ec, "-keyout", ca_key, "-out", ca, "-days", "2", "-subj", "/CN=replay cassette CA",
                "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign"], **quiet)
subprocess.run(["openssl", "req", "-new", *ec, "-keyout", key, "-out", csr, "-subj", "/CN=" + hosts[0]], **quiet)
subprocess.run(["openssl", "x509", "-req", "-in", csr, "-CA", ca, "-CAkey", ca_key, "-CAcreateserial", "-days", "2",
                "-extfile", ext, "-out", cert], **quiet)

# The stub keeps this process's environment: in record mode it reaches the real hosts the way the machine does.
stub = subprocess.Popen([sys.executable, os.path.join(here, "stub.py"), cert, key], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
port = int(stub.stdout.readline())
proxy = "http://127.0.0.1:%d" % port
for name in ("HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"):
    os.environ[name] = proxy
for name in ("NO_PROXY", "no_proxy", "SSL_CERT_DIR"):
    os.environ.pop(name, None)
os.environ["SSL_CERT_FILE"] = ca
os.execv(sys.argv[1], sys.argv[1:])
