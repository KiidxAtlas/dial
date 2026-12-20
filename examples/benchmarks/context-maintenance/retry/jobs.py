def run(job, attempts, pause):
    for i in range(attempts):
        try:
            return job()
        except Exception:
            pause(2 ** i)
