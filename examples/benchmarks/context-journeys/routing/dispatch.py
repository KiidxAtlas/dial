def lane(parcel):
    return 'express' if parcel.get('rush') else 'regular'
