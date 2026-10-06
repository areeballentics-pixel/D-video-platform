"""License endpoints — validation."""

import uuid
from fastapi import APIRouter, Depends, HTTPException, status
from sqlalchemy.ext.asyncio import AsyncSession

from app.api.deps import get_current_user
from app.config import settings
from app.database import get_db
from app.models.user import User
from app.schemas.license import LicenseValidateRequest, LicenseValidateResponse
from app.services.key_service import (
    DeviceMismatch,
    LicenseInvalid,
    VideoNotFound,
    claim_playback_stream,
    check_playback_stream,
    release_playback_stream,
    validate_license,
)

router = APIRouter()


@router.post("/validate", response_model=LicenseValidateResponse)
async def validate_license_endpoint(
    body: LicenseValidateRequest,
    user: User = Depends(get_current_user),
    session: AsyncSession = Depends(get_db),
):
    """Validate that the current user has a license for the given video + device."""
    try:
        video_uuid = uuid.UUID(body.video_id)
    except ValueError:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail="Invalid video ID format",
        )

    try:
        await validate_license(session, user, video_uuid, body.device_fingerprint)
    except DeviceMismatch as e:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail=str(e),
        )
    except VideoNotFound as e:
        # Deleted/unknown video -> no longer licensed, so the player's live
        # re-check stops in-progress playback (QA SP-014).
        return LicenseValidateResponse(
            valid=False,
            message=str(e),
            offline_grace_days=0,
        )
    except LicenseInvalid as e:
        return LicenseValidateResponse(
            valid=False,
            message=str(e),
            offline_grace_days=0,
        )

    # ── Single-device concurrent playback enforcement (QA Req 4) ──
    # If starting playback, claim the active stream lease.
    # If re-validating during playback, check that no other device has taken over.
    if body.claim_stream:
        await claim_playback_stream(user.id, body.device_fingerprint)
    else:
        is_stream_allowed = await check_playback_stream(user.id, body.device_fingerprint)
        if not is_stream_allowed:
            return LicenseValidateResponse(
                valid=False,
                message="Playback started on another device. Only one device may play at a time.",
                offline_grace_days=0,
            )

    return LicenseValidateResponse(
        valid=True,
        offline_grace_days=settings.DEFAULT_OFFLINE_GRACE_DAYS,
        message="License valid",
    )


@router.post("/release")
async def release_license_endpoint(
    body: LicenseValidateRequest,
    user: User = Depends(get_current_user),
):
    """Release the active playback stream lease when video stops."""
    await release_playback_stream(user.id, body.device_fingerprint)
    return {"status": "released"}
