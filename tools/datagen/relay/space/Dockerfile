# GTOpen's solve relay as a container (Render: render.yaml at the repository
# root; a Hugging Face Space works too). See relay.py.
FROM python:3.12-slim

RUN useradd -m -u 1000 user
USER user
ENV HOME=/home/user PATH=/home/user/.local/bin:$PATH PYTHONUNBUFFERED=1
WORKDIR $HOME/app

COPY --chown=user requirements.txt .
RUN pip install --no-cache-dir --user -r requirements.txt
COPY --chown=user check.py relay.py ./

EXPOSE 7860
CMD ["python", "relay.py"]
