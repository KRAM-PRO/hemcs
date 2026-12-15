FROM python:3.12-slim
COPY server.py /opt/probe.py
USER 65534:65534
ENTRYPOINT ["python", "-u", "-B", "/opt/probe.py"]
