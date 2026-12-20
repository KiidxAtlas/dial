def run(pool, job):
    handle = pool.acquire()
    try:
        return job(handle)
    finally:
        pool.release(handle)
