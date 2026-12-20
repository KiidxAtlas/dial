from datetime import datetime


def report_day(timestamp):
    return datetime.fromisoformat(timestamp).date().isoformat()
