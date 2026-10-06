"""Email service for student license distribution and notifications."""

import asyncio
import logging
import smtplib
from email.mime.multipart import MIMEMultipart
from email.mime.text import MIMEText
from email.utils import formataddr

from app.config import settings

logger = logging.getLogger(__name__)


def _send_email_sync(
    to_email: str,
    subject: str,
    text_content: str,
    html_content: str,
    from_email: str,
    from_name: str,
    reply_to: str | None = None,
) -> bool:
    """Synchronous SMTP sender run in background thread."""
    if not settings.SMTP_HOST:
        logger.info(
            "[EMAIL DEV/SIMULATION - SMTP_HOST not set]\n"
            "To: %s\nSubject: %s\nFrom: %s <%s>\nReply-To: %s\n%s",
            to_email, subject, from_name, from_email, reply_to or from_email, text_content
        )
        return True

    msg = MIMEMultipart("alternative")
    msg["Subject"] = subject
    msg["From"] = formataddr((from_name, from_email))
    msg["To"] = to_email
    if reply_to:
        msg["Reply-To"] = reply_to

    msg.attach(MIMEText(text_content, "plain", "utf-8"))
    msg.attach(MIMEText(html_content, "html", "utf-8"))

    try:
        if settings.SMTP_SSL:
            server = smtplib.SMTP_SSL(settings.SMTP_HOST, settings.SMTP_PORT, timeout=15)
        else:
            server = smtplib.SMTP(settings.SMTP_HOST, settings.SMTP_PORT, timeout=15)

        with server:
            if settings.SMTP_TLS and not settings.SMTP_SSL:
                server.starttls()
            if settings.SMTP_USER and settings.SMTP_PASSWORD:
                server.login(settings.SMTP_USER, settings.SMTP_PASSWORD)
            server.sendmail(from_email, [to_email], msg.as_string())

        logger.info("Email sent successfully to %s: %s", to_email, subject)
        return True
    except Exception as e:
        logger.error("Failed to send email to %s: %s", to_email, e)
        return False


async def send_student_license_email(
    student_email: str,
    license_key: str,
    course_name: str,
    tenant_name: str,
    sender_email: str,
    support_email: str | None = None,
) -> bool:
    """Send student their batch license key and instructions via email."""
    if not student_email or not license_key:
        logger.warning("Cannot send license email: missing email or key (email=%s)", student_email)
        return False

    from_email = settings.SMTP_FROM_EMAIL or sender_email
    from_name = tenant_name or settings.SMTP_FROM_NAME
    reply_to = support_email or sender_email

    subject = f"Your Access Key for {course_name} - {tenant_name}"

    text_body = f"""Hello,

You have been enrolled in {course_name} by {tenant_name}.

Here is your License Key to access your course videos:
--------------------------------------------------
{license_key}
--------------------------------------------------

How to watch your course:
1. Download and open the Secure Video Player app: {settings.PLAYER_DOWNLOAD_URL}
2. Enter your license key: {license_key}
3. Enjoy your lectures!

Important security note:
- No password is required. Keep your license key safe.
- You can register up to 2 devices, but only one device can play at a time.

Need help? Contact support at: {reply_to}

Best regards,
{tenant_name} Team
"""

    html_body = f"""<!DOCTYPE html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    body {{ font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif; background-color: #f8fafc; color: #1e293b; margin: 0; padding: 20px; }}
    .card {{ max-width: 580px; margin: 0 auto; background: #ffffff; border-radius: 12px; border: 1px solid #e2e8f0; padding: 32px; box-shadow: 0 4px 6px -1px rgba(0, 0, 0, 0.05); }}
    .header {{ margin-bottom: 24px; border-bottom: 1px solid #f1f5f9; padding-bottom: 16px; }}
    .title {{ font-size: 20px; font-weight: 700; color: #0f172a; margin: 0; }}
    .subtitle {{ font-size: 14px; color: #64748b; margin-top: 4px; }}
    .key-box {{ background: #f8fafc; border: 2px dashed #6366f1; border-radius: 8px; padding: 20px; text-align: center; margin: 24px 0; }}
    .key-label {{ font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: 1px; color: #6366f1; margin-bottom: 8px; display: block; }}
    .key-value {{ font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace; font-size: 22px; font-weight: 700; color: #1e1b4b; letter-spacing: 1.5px; user-select: all; }}
    .steps {{ background: #f1f5f9; border-radius: 8px; padding: 18px 22px; margin: 24px 0; font-size: 14px; line-height: 1.6; }}
    .steps ol {{ margin: 0; padding-left: 20px; }}
    .steps li {{ margin-bottom: 8px; }}
    .steps li:last-child {{ margin-bottom: 0; }}
    .notice {{ font-size: 13px; color: #64748b; background: #fffbeb; border: 1px solid #fef3c7; border-radius: 6px; padding: 12px; margin-top: 20px; }}
    .footer {{ font-size: 12px; color: #94a3b8; text-align: center; margin-top: 32px; border-top: 1px solid #f1f5f9; padding-top: 16px; }}
    .button {{ display: inline-block; background-color: #4f46e5; color: #ffffff !important; font-weight: 600; font-size: 14px; padding: 12px 24px; border-radius: 6px; text-decoration: none; margin-top: 12px; }}
  </style>
</head>
<body>
  <div class="card">
    <div class="header">
      <h1 class="title">{tenant_name}</h1>
      <p class="subtitle">Course Enrollment & Access Pass</p>
    </div>

    <p style="font-size: 15px; line-height: 1.5;">Hello,</p>
    <p style="font-size: 15px; line-height: 1.5;">
      You have been successfully enrolled in <strong>{course_name}</strong>.
      Use your unique <strong>License Key</strong> below to unlock and watch your course videos:
    </p>

    <div class="key-box">
      <span class="key-label">Your License Key</span>
      <div class="key-value">{license_key}</div>
    </div>

    <div class="steps">
      <strong>How to get started:</strong>
      <ol>
        <li>Download and install the Secure Video Player app:</li>
        <li style="list-style: none; margin: 10px 0;"><a href="{settings.PLAYER_DOWNLOAD_URL}" class="button">Download Video Player</a></li>
        <li>Open the player and enter your License Key shown above.</li>
        <li>Start watching your lectures securely!</li>
      </ol>
    </div>

    <div class="notice">
      🔒 <strong>Security & Access Policy:</strong>
      <ul style="margin: 6px 0 0 0; padding-left: 18px;">
        <li>No password is required — access is tied directly to your License Key.</li>
        <li>You can register up to 2 devices, but <strong>only one device may play at a time</strong>.</li>
      </ul>
    </div>

    <div class="footer">
      If you have questions or need assistance, reply to this email or contact support at <a href="mailto:{reply_to}">{reply_to}</a>.<br>
      © {tenant_name}. Powered by Secure Video Platform.
    </div>
  </div>
</body>
</html>
"""

    return await asyncio.to_thread(
        _send_email_sync,
        to_email=student_email,
        subject=subject,
        text_content=text_body,
        html_content=html_body,
        from_email=from_email,
        from_name=from_name,
        reply_to=reply_to,
    )
