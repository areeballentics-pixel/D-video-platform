"""Exercise key login on a new device without production accounts or Redis."""

import asyncio
from unittest.mock import AsyncMock, patch

from unittest import TestCase
from fastapi import HTTPException
from sqlalchemy import create_engine, select
from sqlalchemy.dialects.postgresql import JSONB
from sqlalchemy.ext.compiler import compiles
from sqlalchemy.orm import Session

from app.api import auth
from app.core.security import hash_password
from app.models import Device, DeviceChange, Tenant, User
from app.schemas.auth import LoginRequest, LoginWithKeyRequest


@compiles(JSONB, "sqlite")
def sqlite_json_type(*_args, **_kwargs):
    return "JSON"


def test_key_before_and_after_password_login():
    engine = create_engine("sqlite://")
    for model in (Tenant, User, Device, DeviceChange):
        model.__table__.create(engine)

    with Session(engine, expire_on_commit=False) as db:
        tenant = Tenant(name="Test", slug="test", master_key=b"test")
        db.add(tenant)
        db.flush()
        student = User(
            tenant_id=tenant.id, email="student@example.test",
            license_key="1234-ABCD-5678-EF90", password_hash=hash_password("test-only"),
        )
        db.add(student)
        db.commit()
        # Run real queries against SQLite while adapting the async session API.
        session = AsyncMock()
        session.add = db.add
        for method in ("get", "execute", "commit", "rollback", "flush"):
            setattr(session, method, AsyncMock(side_effect=getattr(db, method)))
        tokens = dict(access_token="test", refresh_token="test", email=student.email,
                      tenant_id=str(tenant.id), user_id=str(student.id))
        key = LoginWithKeyRequest(license_key=student.license_key, device_fingerprint="new-pc")
        password = LoginRequest(email=student.email, password="test-only", device_fingerprint="new-pc")
        with patch.object(auth, "create_tokens", AsyncMock(return_value=tokens)):
            assert db.scalar(select(Device)) is None
            assert asyncio.run(auth.login_with_key(key, session)).email == student.email
            assert db.scalar(select(Device)).user_id == student.id
            assert student.last_login_at is None
            asyncio.run(auth.login(password, session))
            assert asyncio.run(auth.login_with_key(key, session)).email == student.email
            assert len(db.scalars(select(Device)).all()) == 1
            with TestCase().assertRaises(HTTPException) as rejected:
                asyncio.run(auth.login_with_key(key.model_copy(update={"license_key": "bad"}), session))
            assert rejected.exception.status_code == 401
